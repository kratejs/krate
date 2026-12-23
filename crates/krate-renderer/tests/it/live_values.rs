//! Property reads on values that change after setup (`resource.loading`)
//! stay reads in the compiled code, wherever the value went; other
//! property reads are evaluated once, as before.

use std::collections::BTreeMap;
use std::path::Path;

use krate_renderer::client::{
    ImportFacts, Live, compile_module, compile_module_full, live_exports,
};

/// The compiled module on one line.
fn flat(code: &str) -> String {
    code.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn page_with(imports: &str, setup: &str, markup: &str, live: &BTreeMap<String, Live>) -> String {
    let source = format!(
        "import {{ createResource, createSignal, createEffect, createMemo }} from '@krate/runtime';\n{imports}\nexport default function Page(props) {{\n{setup}\nreturn <main>{markup}</main>;\n}}"
    );
    let m = compile_module_full(
        Path::new(""),
        "page.tsx",
        &source,
        &ImportFacts {
            live: live.clone(),
            inert: BTreeMap::from([("plain".to_owned(), None)]),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e:#?}\n{source}"));
    flat(&m.code)
}

fn page(setup: &str, markup: &str) -> String {
    page_with("", setup, markup, &BTreeMap::new())
}

#[track_caller]
fn has(code: &str, wants: &[&str]) {
    for want in wants {
        assert!(code.contains(want), "missing `{want}` in\n{code}");
    }
}

const R: &str = "const [r, { refetch }] = createResource(1, load);";

#[test]
fn reads_are_live_in_every_position() {
    let code = page(
        &format!("{R}\nconst busy = r.loading;"),
        "{r.loading ? 'L' : r()}{r.loading && <b>x</b>}{r.state}{r['state']}{!r.loading}{`is ${r.state}`}{busy}\
         <p class={r.loading ? 'on' : 'off'} title={`at ${r.state}`} hidden={!r.error}>x</p>\
         <Child busy={r.loading} text={`now ${r.state}`} />",
    );
    has(
        &code,
        &[
            "const [r, { refetch }] = createResource(1, load);",
            "$$cond(() => r.loading, () => \"L\", () => $$dyn(() => r()))",
            "$$and(() => r.loading, ",
            "$$dyn(() => r.state)",
            "$$dyn(() => r[\"state\"])",
            "$$dyn(() => !r.loading)",
            "$$dyn(() => `is ${r.state}`)",
            "$krateDerived(() => r.loading, ",
            "$$dyn(() => busy())",
            "class: () => r.loading ? \"on\" : \"off\"",
            "title: () => `at ${r.state}`",
            "hidden: () => !r.error",
            "get busy() { return r.loading; }",
            "get text() { return `now ${r.state}`; }",
        ],
    );
}

/// The source's reads belong to the resource, which requests again: the
/// component does not make another resource.
#[test]
fn a_resource_is_made_once() {
    for args in [
        "() => id(), load",
        "id, load",
        "() => props.id, (n) => load(n, props.kind)",
        "1, load, { initialData: props.user }",
    ] {
        let code = page(
            &format!(
                "const [id] = createSignal(1);\nconst [r, {{ refetch }}] = createResource({args});"
            ),
            "{r.loading}<button onClick={() => refetch()}>x</button>",
        );
        has(
            &code,
            &[
                "const [r, { refetch }] = createResource(",
                "$$dyn(() => r.loading)",
                "=> refetch()",
            ],
        );
        assert!(!code.contains("krateDerived"), "{code}");
    }
}

#[test]
fn reads_are_live_through_aliases_and_destructuring() {
    let code = page(
        "const res = createResource(1, load);\nconst user = res[0];\nconst [again] = res;\nconst { state } = user;\nconst box = { user };\nconst [{ loading, error: failed }, actions] = createResource(2, load);",
        "{res[0].loading}{user.loading}{again.error}{state}{box.user.loading}{loading}{failed}",
    );
    has(
        &code,
        &[
            "const user = res[0];",
            "$$dyn(() => res[0].loading)",
            "$$dyn(() => user.loading)",
            "$$dyn(() => again.error)",
            "().state)",
            "().user.loading)",
            "()[0].loading)",
            "()[0].error)",
        ],
    );
}

#[test]
fn reads_are_live_through_lists_functions_and_module_values() {
    let code = page_with(
        "const [shared] = createResource(1, load);\nconst make = (id) => createResource(id, load)[0];\nfunction both(id) { const r = make(id); return { user: r, posts: make(id) }; }",
        "const all = [1, 2].map((id) => make(id));\nconst { user } = both(3);",
        "{shared.loading}{user.loading}{all.map((one) => <i>{one.loading}</i>)}",
        &BTreeMap::new(),
    );
    has(
        &code,
        &[
            "$$dyn(() => shared.loading)",
            "$$dyn(() => user.loading)",
            "$$dyn(() => one().loading)",
        ],
    );
}

/// A live read runs again when what it read changes: one that makes the
/// resource would request forever.
#[test]
fn a_read_does_not_make_the_resource_again() {
    let code = page_with(
        "const make = (id) => createResource(id, load)[0];\nconst made = make(1);\nconst same = () => made;",
        "",
        "{make(2).loading}{createResource(3, load)[0].state}{same().loading}",
        &BTreeMap::new(),
    );
    has(
        &code,
        &[
            " make(2).loading, ",
            " createResource(3, load)[0].state, ",
            "$$dyn(() => same().loading)",
        ],
    );
}

/// What a project module exports is known; what a package returns is not,
/// so the names a resource has are read live.
#[test]
fn reads_are_live_through_imports() {
    let user = "import { createResource as make } from '@krate/runtime';\nexport const [shared, actions] = make(1, load);\nexport function createUser(id) { const [r, a] = make(id, load); return [r, a]; }\nconst all = make(1, load);\nexport { all as everything };\nexport default (id) => make(id, load)[0];\nexport const plain = () => ({ state: 'NY' });";
    let exports = live_exports("user.ts", user, &ImportFacts::default());
    assert_eq!(
        exports.keys().map(String::as_str).collect::<Vec<_>>(),
        ["createUser", "default", "everything", "shared"]
    );
    let mut live = exports.clone();
    live.insert("byDefault".into(), exports["default"].clone());
    live.insert("ns".into(), Live::Record(exports));
    let code = page_with(
        "import byDefault, { shared, createUser, everything, plain } from './user';\nimport * as ns from './user';\nimport { query } from 'some-query';",
        "const [mine] = createUser(3);\nconst other = byDefault(4);\nconst [third] = ns.createUser(5);\nconst p = plain();\nconst q = query();\nconst { error, data } = query();",
        "{shared.loading}{mine.loading}{everything[0].state}{other.error}{third.loading}{p.state}{q.loading}{q.name}{error}{data}",
        &live,
    );
    has(
        &code,
        &[
            "$$dyn(() => shared.loading)",
            "$$dyn(() => mine.loading)",
            "$$dyn(() => everything[0].state)",
            "$$dyn(() => other.error)",
            "$$dyn(() => third.loading)",
            "$$dyn(() => q().loading)",
            "().error)",
            "$$dyn(() => q().name)",
            ", p.state, ",
        ],
    );
}

#[test]
fn hook_results_read_whole_are_live() {
    let src = "import { useActionState, useOptimistic, useState, useTransition } from 'react';\nexport default function Page() {\nconst form = useActionState(save, null); const move = useTransition(); const seen = useOptimistic(1); const n = useState(0);\nreturn <main>{form[2] ? 'busy' : form[0]}{move[0]}{seen[0]}{n[0] + 1}<button onClick={() => n[1](2)}>x</button></main>;\n}";
    let code = flat(&compile_module("page.tsx", src).unwrap().code);
    has(
        &code,
        &[
            "$$cond(() => form()[2], ",
            "$$dyn(() => form()[0])",
            "$$dyn(() => move()[0])",
            "$$dyn(() => seen()[0])",
            "$$dyn(() => n()[0] + 1)",
        ],
    );
}

#[test]
fn the_current_route_is_live() {
    let src = "import { krateCurrentRoute } from '@krate/runtime';\nexport default function Page() {\nconst now = krateCurrentRoute();\nreturn <main>{krateCurrentRoute().pathname}{now.search}</main>;\n}";
    let code = flat(&compile_module("page.tsx", src).unwrap().code);
    has(
        &code,
        &[
            "$$dyn(() => krateCurrentRoute().pathname)",
            "$$dyn(() => now().search)",
        ],
    );
}

#[test]
fn reads_of_data_stay_static() {
    let src = "function getThing() { return [{ state: 'on' }]; }\nconst config = { error: 'none' };\nconst local = { loading: false, state: 'x' };\nexport default function Page() {\nconst t = getThing(); const o = { state: 'NY', error: null }; const [a] = getThing();\nreturn <p title={t.state}>{t.loading}{o.state}{local.loading}{config.error}{a.state}{['a'].map((x) => <i>{x.state}</i>)}</p>;\n}";
    let code = flat(&compile_module("page.tsx", src).unwrap().code);
    for never in ["dyn(", "cond(", "krateDerived", "() => t.", "() => o."] {
        assert!(!code.contains(never), "`{never}` in\n{code}");
    }
}
