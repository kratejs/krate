//! Class-name helpers fold at build time: `clsx`, `twMerge`, `cn` and
//! `cva` from @krate/runtime, from the npm packages and from a project's
//! own `cn`, checked against the vectors the runtime's Vitest suite and
//! the Go compiler share.

use std::collections::BTreeMap;

use crate::common::*;
use krate_ir::html::{RenderOptions, render_page};
use krate_ir::{ModuleSet, SourceLoader, compile_page_in};
use oxc_allocator::Allocator;

fn html(src: &str) -> String {
    render_source(&context(), "page.tsx", src, false).expect("compile")
}

/// The class attribute of the first element, unescaped (None when absent).
fn class_of(html: &str) -> Option<String> {
    let start = html.find("class=\"")? + 7;
    let end = start + html[start..].find('"')?;
    Some(
        html[start..end]
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

#[test]
fn shared_vectors_match_the_runtime() {
    let path = repo_root().join("packages/runtime/src/testdata/class-merge-vectors.json");
    let vectors: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(path).expect("vectors")).expect("json");
    assert!(vectors.len() >= 100, "only {} vectors", vectors.len());
    let mut failures = Vec::new();
    for v in &vectors {
        let f = v["fn"].as_str().expect("fn");
        let src = if f == "cva" {
            let mut decl = v["base"].to_string();
            if let Some(c) = v.get("config") {
                decl.push_str(", ");
                decl.push_str(&c.to_string());
            }
            format!(
                "import {{ cva }} from '@krate/runtime';\nconst variants = cva({decl});\nexport default function App() {{ return <div class={{variants({})}}>x</div>; }}",
                v["selection"]
            )
        } else {
            let args = match v.get("src").and_then(|s| s.as_str()) {
                Some(s) if !s.is_empty() => s.to_owned(),
                _ => v["args"]
                    .as_array()
                    .expect("args")
                    .iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            format!(
                "import {{ {f} }} from '@krate/runtime';\nexport default function App() {{ return <div class={{{f}({args})}}>x</div>; }}"
            )
        };
        let out = html(&src);
        let want = v["expected"].as_str().expect("expected");
        let have = class_of(&out).unwrap_or_default();
        if have != want {
            failures.push(format!("{}: {have:?}, want {want:?} ({out})", v["name"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// An in-memory project; `@/` names its src directory.
struct Files(BTreeMap<String, String>);

impl SourceLoader for Files {
    fn resolve(&self, _importer: &str, spec: &str) -> Option<String> {
        let rest = spec.strip_prefix("@/")?;
        [".ts", ".tsx"]
            .iter()
            .map(|e| format!("/app/src/{rest}{e}"))
            .find(|p| self.0.contains_key(p))
    }

    fn load(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

fn build(files: &[(&str, &str)]) -> String {
    let files = Files(
        files
            .iter()
            .map(|(p, s)| ((*p).to_owned(), (*s).to_owned()))
            .collect(),
    );
    let ctx = context();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let page = "/app/src/pages/index.tsx";
    let i = set
        .add_entry(&alloc, page, &files.0[page], &ctx.tiers)
        .expect("page parses");
    set.load_imports(&alloc, &ctx.tiers, &files);
    let ir = compile_page_in(&ctx, &alloc, &set, i, &[]).expect("compiles");
    render_page(&ir, RenderOptions::default())
}

#[test]
fn shadcn_project_helpers_fold() {
    // The npm packages are never loaded: their exports are bound by name,
    // and so is a project's `cn`.
    let out = build(&[
        (
            "/app/src/lib/utils.ts",
            "import { type ClassValue, clsx } from \"clsx\"\nimport { twMerge } from \"tailwind-merge\"\nexport function cn(...inputs: ClassValue[]) { return twMerge(clsx(inputs)) }",
        ),
        (
            "/app/src/lib/button.ts",
            "import { cva } from \"class-variance-authority\"\nexport const buttonVariants = cva(\"inline-flex px-4 py-2\", { variants: { variant: { default: \"bg-blue-600\", ghost: \"bg-transparent\" }, size: { sm: \"px-2 py-1\", lg: \"px-8 py-3\" } }, defaultVariants: { variant: \"default\", size: \"sm\" } })",
        ),
        (
            "/app/src/pages/index.tsx",
            r#"import { useState } from "react"
import { cn } from "@/lib/utils"
import { buttonVariants } from "@/lib/button"
import clsx from "clsx"
import { twMerge } from "tailwind-merge"
function Button({ variant, size, className }: { variant?: "default" | "ghost"; size?: "sm" | "lg"; className?: string }) {
  return <button className={cn(buttonVariants({ variant, size }), className)}>go</button>
}
export default function Page() {
  const [on] = useState(false)
  const [late] = useState(() => Math.random() > 2 ? "x" : "y")
  return (
    <main>
      <p className={cn("p-4 text-sm", "p-2", false && "hidden")}>a</p>
      <p className={clsx("x", { y: true, z: false }, ["w"], 0, NaN)}>b</p>
      <p className={twMerge("px-2 py-1", "p-3")}>c</p>
      <p className={cn("base", on && "on")}>d</p>
      <Button variant="ghost" size="lg" className="mt-2" />
      <Button />
    </main>
  )
}"#,
        ),
    ]);
    assert_eq!(
        out,
        "<main><p class=\"text-sm p-2\">a</p><p class=\"x y w\">b</p><p class=\"p-3\">c</p><p class=\"base\">d</p><button class=\"inline-flex bg-transparent px-8 py-3 mt-2\">go</button><button class=\"inline-flex bg-blue-600 px-2 py-1\">go</button></main>"
    );
}

#[test]
fn npm_cva_joins_and_runtime_cva_merges() {
    // class-variance-authority does not merge: px-4 stays beside px-8.
    let cfg = "{ variants: { size: { lg: 'px-8', none: null } }, compoundVariants: [{ size: 'lg', className: 'cmp' }] }";
    let npm = html(&format!(
        "import {{ cva }} from 'class-variance-authority';\nconst v = cva('px-4', {cfg});\nexport default function P() {{ return <p className={{v({{ size: 'lg', class: 'x', className: 'y' }})}}>a</p>; }}"
    ));
    assert_eq!(npm, "<p class=\"px-4 px-8 cmp x y\">a</p>");
    let krate = html(&format!(
        "import {{ cva }} from '@krate/runtime';\nconst v = cva('px-4', {cfg});\nexport default function P() {{ return <p className={{v({{ size: 'lg', class: 'x', className: 'y' }})}}>a</p>; }}"
    ));
    assert_eq!(krate, "<p class=\"px-8 x\">a</p>");
}

#[test]
fn unknown_class_values_stay_with_the_browser() {
    // A value the build cannot know is never dropped silently: the
    // attribute is left to the client (and the page hydrates).
    let src = "import { cn } from '@/lib/utils';\nimport { flag } from 'some-package';\nexport default function P() { return <p className={cn('a', flag && 'b')}>x</p>; }";
    let alloc = Allocator::default();
    let ctx = context();
    let module = krate_ir::Module::parse(&alloc, "page.tsx", src, &ctx.tiers).expect("parse");
    let ir = krate_ir::compile_page(&ctx, &alloc, &module, &[]).expect("compile");
    assert!(ir.needs_client());
    assert!(ir.unresolved > 0);
    let out = render_page(&ir, RenderOptions::default());
    assert_eq!(out, "<p>x</p>");
}

#[test]
fn a_local_function_named_cn_runs_as_written() {
    // Only imports bind the helpers: a project function in the page is
    // evaluated, whatever its name.
    let out = html(
        "function cn(...a: string[]) { return a.join('+') }\nexport default function P() { return <p className={cn('a', 'b')}>x</p>; }",
    );
    assert_eq!(out, "<p class=\"a+b\">x</p>");
}

#[test]
fn classnames_folds_as_clsx() {
    let out = html(
        "import cx from 'classnames';\nexport default function P() { return <p className={cx('a', { b: true, c: false }, ['d', null], 0)}>x</p>; }",
    );
    assert_eq!(out, "<p class=\"a b d\">x</p>");
}
