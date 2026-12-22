//! Custom hooks imported in every way a project can write it: what an
//! import is compiled as depends on the file it resolves to and where the
//! hook is defined, not on the text of the specifier.

use crate::common::*;
use crate::react::{assert_clean, browser, smoke};

const HOOKS: &str = r#"import { useState } from 'react';
export function useCount(start: number, step?: number) {
  const [n, setN] = useState(start);
  return { n, add: () => setN(n + (step ?? 1)) };
}
export const usePair = (start = 1) => {
  const pair = useState(start);
  return pair;
};
export default function useDefault(start: number) {
  const [n, setN] = useState(start);
  return [n, () => setN(n + 1)] as const;
}
"#;

/// A project whose pages import the hooks through relative paths, tsconfig
/// `paths` and `baseUrl`, package.json `imports`, an index file, a linked
/// workspace package and an installed one.
fn hooks_project(name: &str) -> std::path::PathBuf {
    let root = project(name);
    write(
        &root,
        "package.json",
        r##"{"name":"hooks-fixture","private":true,"type":"module","imports":{"#lib/*":"./src/lib/*"}}"##,
    );
    write(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"./src","jsx":"preserve","module":"esnext","moduleResolution":"bundler","paths":{"@/*":["./*"]}}}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    link_package(&root, "@krate/motion", &repo().join("packages/motion"));
    write(&root, "src/lib/hooks.ts", HOOKS);
    write(
        &root,
        "src/lib/index.ts",
        "export * from './hooks';\nexport { default as useMain } from './hooks';\nexport { usePlain, usePlain as useOther } from 'plain-hooks';\n",
    );
    // A workspace package that ships its source.
    write(
        &root,
        "packages/shared/package.json",
        r#"{"name":"shared-hooks","type":"module","exports":"./src/index.ts"}"#,
    );
    write(
        &root,
        "packages/shared/src/index.ts",
        "export * from './hooks';\n",
    );
    write(&root, "packages/shared/src/hooks.ts", HOOKS);
    link_package(&root, "shared-hooks", &root.join("packages/shared"));
    // An installed package: its hook takes and returns plain values.
    write(
        &root,
        "node_modules/plain-hooks/package.json",
        r#"{"name":"plain-hooks","version":"1.0.0","type":"module","main":"./index.js"}"#,
    );
    write(
        &root,
        "node_modules/plain-hooks/index.js",
        "export function usePlain(a, b) { return { sum: a + (b === undefined ? 100 : b), kind: typeof a }; }\n",
    );
    root
}

/// The build configuration with the project's tsconfig.json.
fn aliased(root: &std::path::Path) -> krate_bundler::AppConfig {
    let loaded = krate_config::load_with(&root.to_string_lossy(), &Default::default());
    let mut cfg = config(root);
    cfg.resolver = krate_frontend::Resolver::from_config(&loaded.0.expect("config"));
    cfg
}

/// A component that uses `useCount` as `imports` binds it.
fn counter(name: &str, imports: &str, call: &str) -> String {
    format!(
        "{imports}\nexport default function Counter() {{\n  const {{ n, add }} = {call}(5);\n  const both = {call}(1, 10);\n  return <p id=\"{name}\" onClick={{() => {{ add(); both.add(); }}}}>{{n}} {{both.n}} {{n > 5 ? 'more' : 'five'}}</p>;\n}}\n"
    )
}

#[test]
fn hooks_work_through_every_import() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = hooks_project("hook-imports");
    let ways = [
        (
            "relative",
            "import { useCount } from '../lib/hooks';",
            "useCount",
        ),
        (
            "alias",
            "import { useCount } from '@/lib/hooks';",
            "useCount",
        ),
        (
            "base-url",
            "import { useCount } from 'lib/hooks';",
            "useCount",
        ),
        (
            "hash",
            "import { useCount } from '#lib/hooks.ts';",
            "useCount",
        ),
        ("barrel", "import { useCount } from '@/lib';", "useCount"),
        (
            "workspace",
            "import { useCount } from 'shared-hooks';",
            "useCount",
        ),
        (
            "renamed",
            "import { useCount as useIt } from '@/lib/hooks';",
            "useIt",
        ),
        (
            "namespace",
            "import * as hooks from '@/lib/hooks';",
            "hooks.useCount",
        ),
    ];
    let mut page = String::new();
    let mut markup = String::new();
    for (i, (name, imports, call)) in ways.into_iter().enumerate() {
        write(
            &root,
            &format!("src/ways/{name}.tsx"),
            &counter(name, imports, call),
        );
        page.push_str(&format!("import Way{i} from '../ways/{name}';\n"));
        markup.push_str(&format!("<Way{i} />"));
    }
    write(
        &root,
        "src/pages/ways.tsx",
        &format!("{page}export default function Page() {{ return <main>{markup}</main>; }}\n"),
    );
    // A default import, a renamed default of an index file, a hook whose
    // state pair is passed on, inline calls, and what a package exports.
    write(
        &root,
        "src/pages/index.tsx",
        r#"import useDefault from '@/lib/hooks';
import { useMain, usePair, usePlain, useOther } from '@/lib';
import * as all from '@/lib';
import { usePlain as useDirect } from 'plain-hooks';
import { useMotionValue, useTransform } from '@krate/motion';
function Show(props: { pair: [number, (n: number) => void] }) {
  return <button id="show" onClick={() => props.pair[1](props.pair[0] + 1)}>{props.pair[0]}</button>;
}
export default function Page() {
  const [a, addA] = useDefault(1);
  const [b, addB] = useMain(10);
  const pair = usePair();
  const x = useMotionValue(2);
  const y = useTransform(x, (v: number) => v * 10);
  const plain = usePlain(1);
  return (
    <main>
      <p id="defaults">{a} {b}</p>
      <Show pair={pair} />
      <p id="inline">{usePair(7)[0]} {all.usePair(8)[0]}</p>
      <p id="plain">{plain.sum} {plain.kind} {useOther(1, 2).sum} {useDirect(3, 4).sum}</p>
      <p id="motion">{y.get()}</p>
      <button id="add" onClick={() => { addA(); addB(); }}>add</button>
    </main>
  );
}
"#,
    );
    let cfg = aliased(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let texts = |text: &str| {
        let all: Vec<String> = ways.iter().map(|w| format!("{}: {text}", w.0)).collect();
        all.join(", ")
    };
    let read =
        "Array.from(document.querySelectorAll('p'), (p) => p.id + ': ' + p.textContent).join(', ')";
    let pages = serde_json::json!([
        { "path": "/", "steps": [
            { "text": "#defaults", "is": "1 10" },
            { "text": "#inline", "is": "7 8" },
            { "text": "#plain", "is": "101 number 3 7" },
            { "text": "#motion", "is": "20" },
            { "click": "#add" },
            { "text": "#defaults", "is": "2 11" },
            { "click": "#show" },
            { "text": "#show", "is": "2" },
        ]},
        { "path": "/ways/", "steps": [
            { "eval": read, "is": texts("5 1 five") },
            { "eval": "document.querySelectorAll('p').forEach((p) => p.click()), 0", "is": 0 },
            { "eval": read, "is": texts("6 11 more") },
        ]},
    ]);
    assert_clean(&smoke(&cfg, &browser, pages));
}

/// The compiled callers, without a browser.
#[test]
fn only_hooks_compiled_here_get_getters() {
    let root = hooks_project("hook-callers");
    let page = |name: &str, text: &str| write(&root, &format!("src/pages/{name}.tsx"), text);
    page(
        "index",
        "import { useCount } from '@/lib/hooks';\nimport { usePlain } from '@/lib';\nimport { usePlain as useDirect } from 'plain-hooks';\nexport default function Page() {\n  const { n } = useCount(5);\n  const a = usePlain(1);\n  const b = useDirect(2);\n  return <main>{n}{a.sum}{b.sum}</main>;\n}\n",
    );
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let cfg = aliased(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let code = all_js(&cfg.out_dir);
    for want in [
        "useCount(() => 5, () => void 0)",
        "= usePlain(1)",
        "= usePlain(2)",
    ] {
        assert!(code.contains(want), "missing {want}");
    }
}
