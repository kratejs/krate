//! Custom hooks that return a React hook's result: directly, with a
//! fallback, after a check, in an object or an array. In the same module and
//! imported, in the components of a page and in islands.

use crate::common::*;
use crate::react::{assert_clean, browser, smoke};

/// The hooks, which `cart` prefixes so one page can use several copies.
const HOOKS: &str = r#"import { createContext, useCallback, useContext, useEffect, useMemo, useReducer, useRef, useState, useSyncExternalStore } from 'react';
type Cart = { n: number; add: () => void };
export const Ctx = createContext<Cart | null>(null);
export const useCart = () => useContext(Ctx);
export function useCartFn() { return useContext(Ctx); }
export const useCartOr = (n: number) => useContext(Ctx) ?? { n, add: () => {} };
export const useCartOr2 = (n: number) => { const c = useContext(Ctx); return c ? c : { n, add: () => {} }; };
export function useStrict() {
  const cart = useContext(Ctx);
  if (!cart) throw new Error('no cart');
  return cart;
}
export function useStrictTwice() {
  const cart = useContext(Ctx);
  if (!cart) throw new Error('no cart');
  const twice = useMemo(() => cart.n * 2, [cart.n]);
  const [own, setOwn] = useState(cart.n);
  return { twice, own, bump: () => setOwn(own + 1) };
}
export const useCount = (start = 0) => useState(start);
export const useToggle = () => useReducer((on: boolean) => !on, false);
export const useDouble = (n: number) => useMemo(() => n * 2, [n]);
export const useSeen = () => useRef(0);
export const useAdd = (set: (n: number) => void, n: number) => useCallback(() => set(n + 1), [n]);
const subscribers = new Set<() => void>();
let external = 1;
export const bumpStore = () => { external += 1; subscribers.forEach((f) => f()); };
export const useStore = () => useSyncExternalStore((f) => { subscribers.add(f); return () => subscribers.delete(f); }, () => external, () => 1);
export const useNested = () => useCartOr(7);
export const useParts = () => ({ cart: useContext(Ctx), count: useCount(5), ref: useRef('r') });
export const useList = () => [useCart(), useCount(6)[0]] as const;
export const useOnce = (f: () => void) => useEffect(f, []);
export function useLate() { let cart = useContext(Ctx); if (!cart) cart = { n: -1, add: () => {} }; return cart.n; }
"#;

/// A component that uses every hook, imported with `imports`.
fn user(name: &str, imports: &str) -> String {
    format!(
        r#"{imports}
export default function User() {{
  const cart = useCart();
  const [n, setN] = useCount(3);
  const [on, toggle] = useToggle();
  const double = useDouble(n);
  const seen = useSeen();
  const add = useAdd(setN, n);
  const store = useStore();
  const strict = useStrictTwice();
  const {{ cart: again, count: [five, setFive], ref }} = useParts();
  const [listed, six] = useList();
  const [mounted, setMounted] = useState('no');
  useOnce(() => {{ seen.current += 1; setMounted('yes' + seen.current); }});
  return (
    <section>
      <p id="{name}-context">{{cart!.n}} {{useCartFn()!.n}} {{useCartOr(9).n}} {{useCartOr2(9).n}} {{useStrict().n}} {{useNested().n}} {{useLate()}}</p>
      <p id="{name}-state">{{n}} {{on ? 'on' : 'off'}} {{double}} {{store}} {{mounted}}</p>
      <p id="{name}-results">{{strict.twice}} {{strict.own}} {{again!.n}} {{five}} {{ref.current}} {{listed!.n}} {{six}}</p>
      <button id="{name}-go" onClick={{() => {{ add(); toggle(); setFive(five + 1); strict.bump(); }}}}>go</button>
    </section>
  );
}}
"#
    )
}

const NAMES: &str = "useCart, useCartFn, useCartOr, useCartOr2, useStrict, useStrictTwice, useCount, useToggle, useDouble, useSeen, useAdd, useStore, useNested, useParts, useList, useOnce, useLate";

fn project_with_hooks(name: &str) -> std::path::PathBuf {
    let root = project(name);
    write(
        &root,
        "package.json",
        r#"{"name":"hook-values","private":true,"type":"module"}"#,
    );
    write(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":".","jsx":"preserve","module":"esnext","moduleResolution":"bundler","paths":{"@/*":["./src/*"]}}}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    write(&root, "src/lib/hooks.ts", HOOKS);
    write(
        &root,
        "packages/shared/package.json",
        r#"{"name":"shared-hooks","type":"module","exports":"./index.ts"}"#,
    );
    write(&root, "packages/shared/index.ts", HOOKS);
    link_package(&root, "shared-hooks", &root.join("packages/shared"));
    for (name, from) in [
        ("relative", "../lib/hooks"),
        ("alias", "@/lib/hooks"),
        ("package", "shared-hooks"),
    ] {
        write(
            &root,
            &format!("src/parts/{name}.tsx"),
            &user(
                name,
                &format!(
                    "import {{ useState }} from 'react';\nimport {{ {NAMES} }} from '{from}';"
                ),
            ),
        );
    }
    write(&root, "src/parts/same.tsx", &user("same", HOOKS));
    write(
        &root,
        "src/parts/Shop.tsx",
        r#"import { useState } from 'react';
import { Ctx, bumpStore } from '@/lib/hooks';
import { Ctx as Shared, useCartOr } from 'shared-hooks';
import { Ctx as Same } from './same';
import Relative from './relative';
import Alias from './alias';
import Package from './package';
import SameUser from './same';
function Outside() { return <p id="outside">{useCartOr(9).n}</p>; }
export default function Shop() {
  const [n, setN] = useState(1);
  const cart = { n, add: () => setN(n + 1) };
  return (
    <main>
      <Outside />
      <Ctx.Provider value={cart}><Relative /><Alias /></Ctx.Provider>
      <Shared.Provider value={cart}><Package /></Shared.Provider>
      <Same.Provider value={cart}><SameUser /></Same.Provider>
      <button id="add" onClick={() => { cart.add(); bumpStore(); }}>add</button>
    </main>
  );
}
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import Shop from '../parts/Shop';\nexport default function Page() { return <Shop />; }\n",
    );
    write(
        &root,
        "src/pages/island.tsx",
        "import Shop from '../parts/Shop';\nexport default async function Page() { await Promise.resolve(); return <div><Shop /></div>; }\n",
    );
    root
}

#[test]
fn hooks_that_return_a_hook_work_in_the_browser() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = project_with_hooks("hook-values");
    let loaded = krate_config::load_with(&root.to_string_lossy(), &Default::default());
    let mut cfg = config(&root);
    cfg.resolver = krate_frontend::Resolver::from_config(&loaded.0.expect("config"));
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let mut steps = vec![serde_json::json!({ "text": "#outside", "is": "9" })];
    // The store of src/lib is bumped, the other copies keep theirs.
    let mut check = |cart: u32, own: u32, on: &str, bumped: u32| {
        for part in ["relative", "alias", "package", "same"] {
            let store = if matches!(part, "relative" | "alias") {
                bumped
            } else {
                1
            };
            let c = cart;
            for (id, text) in [
                ("context", format!("{c} {c} {c} {c} {c} {c} {c}")),
                (
                    "state",
                    format!("{} {on} {} {store} yes1", 2 + own, 2 * (2 + own)),
                ),
                (
                    "results",
                    format!("{} {own} {c} {} r {c} 6", 2 * c, 4 + own),
                ),
            ] {
                steps.push(serde_json::json!({ "text": format!("#{part}-{id}"), "is": text }));
            }
        }
        steps.push(serde_json::json!({ "click": "#add" }));
        for part in ["relative", "alias", "package", "same"] {
            steps.push(serde_json::json!({ "click": format!("#{part}-go") }));
        }
    };
    check(1, 1, "off", 1);
    check(2, 2, "on", 2);
    check(3, 3, "off", 3);
    let pages = serde_json::json!([
        { "path": "/", "steps": steps },
        { "path": "/island/", "steps": steps },
    ]);
    assert_clean(&smoke(&cfg, &browser, pages));
}
