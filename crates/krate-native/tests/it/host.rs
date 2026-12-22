//! Host code split from its UI and bundled. The cases are those of
//! `hostts/*_test.go`, and some that Go has no test for. The bundles run in
//! QuickJS with a registry that stands for the shell.

use std::path::Path;

use krate_bundler::RolldownBundler;
use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native::host::{HostCode, Kind, Options, split};
use krate_native::placement::analyze;

use crate::common::{Files, files, places};

const PACKAGE: &str = r#"{"name":"@krate/app","version":"0.0.0","type":"module","exports":{".":"./index.js","./host":"./host.js","./db":"./db.js"}}"#;
const HOST: &str = "export function hostSignal(initial) {
  let value = initial;
  const sig = { get: () => value, set(v) { value = v; } };
  Object.defineProperty(sig, '__krateHostSignal', { value: true });
  return sig;
}
";
const REGISTRY: &str = "globalThis.__krateHost = {
  regs: {},
  register(id, fn, kind) { this.regs[id] = { fn, kind }; },
  registerSignal(id, sig) { this.regs[id] = { sig, kind: 'signal' }; },
};
";

pub fn app(all: &[(&str, &str)]) -> Files {
    let f = files(all);
    f.write("package.json", r#"{"name":"t","type":"module"}"#);
    f.write("node_modules/@krate/app/package.json", PACKAGE);
    f.write(
        "node_modules/@krate/app/index.js",
        "export const call = 1;\n",
    );
    f.write("node_modules/@krate/app/host.js", HOST);
    f.write(
        "node_modules/@krate/app/db.js",
        "export const db = { insert(row) { return { ok: true, row }; } };\n",
    );
    f
}

fn build(f: &Files) -> Result<HostCode, Vec<Diagnostic>> {
    let project = f.project();
    let placed = analyze(&project);
    assert!(placed.errors.is_empty(), "{:#?}", placed.errors);
    let options = Options {
        entries: Vec::new(),
        out: f.root().join(".krate/native"),
        bundler: &RolldownBundler,
    };
    split(&project, &placed, &options)
}

pub fn built(f: &Files) -> HostCode {
    build(f).unwrap_or_else(|e| panic!("{e:#?}"))
}

pub fn overlay<'c>(f: &Files, code: &'c HostCode, path: &str) -> &'c str {
    &code.overlays[&krate_diag::paths::native(f.root().join(path))]
}

fn ids(code: &HostCode) -> Vec<String> {
    let id = |r: &krate_native::host::Registration| format!("{} {}", r.id, r.kind.as_str());
    code.registered.iter().map(id).collect()
}

/// Evaluates an expression where the bundle has registered its functions.
fn run(bundle: &Path, expression: &str) -> serde_json::Value {
    let code = std::fs::read_to_string(bundle).expect("the bundle");
    let options = krate_jseval::Options {
        source: format!(
            "{REGISTRY}{code}\nconst regs = __krateHost.regs;\nPromise.resolve({expression}).then((v) => {{ globalThis.__krateEvalResult = v; }}, (e) => {{ globalThis.__krateEvalError = String(e); }});"
        ),
        resolve_dir: bundle.parent().expect("a directory").to_owned(),
        sourcefile: Some("run.js".into()),
        await_jobs: true,
        ..krate_jseval::Options::default()
    };
    krate_jseval::eval(&options).unwrap_or_else(|e| panic!("{e}\n{code}"))
}

#[test]
fn a_host_module_and_its_stub() {
    let f = app(&[
        (
            "src/lib/tasks.host.ts",
            "import { hostSignal } from '@krate/app/host';
import { db } from '@krate/app/db';
export const count = hostSignal(3);
export async function add(a: number, b: number) { count.set(count.get() + 1); return a + b; }
export async function* ticks(n: number) { for (let i = 0; i < n; i++) yield i; }
export const save = (x: string) => db.insert({ secret: 'HOSTONLY', x });
export { away } from './away';
export const notCallable = 42;
export function unused() { return 1; }
export default async () => 'default';
",
        ),
        ("src/lib/away.ts", "export const away = () => 'far';\n"),
        (
            "src/pages/index.tsx",
            "import all, { count, add, ticks, save, away as far } from '../lib/tasks.host';
export default function P() { return <p>{count()}{[all, add, ticks, save, far].join()}</p>; }
",
        ),
    ]);
    let code = built(&f);
    assert_eq!(
        ids(&code),
        [
            "src/lib/tasks.host.add func",
            "src/lib/tasks.host.away auto",
            "src/lib/tasks.host.count signal",
            "src/lib/tasks.host.default func",
            "src/lib/tasks.host.save func",
            "src/lib/tasks.host.ticks stream",
        ]
    );
    assert_eq!(code.registered[0].line, 4);
    let bundle = &code.groups[0].bundle;
    assert_eq!(bundle, &f.root().join(".krate/native/host/host.js"));
    for (expression, value) in [
        ("regs['src/lib/tasks.host.add'].fn(2, 3)", "5"),
        (
            "regs['src/lib/tasks.host.add'].fn(2, 3).then(() => regs['src/lib/tasks.host.count'].sig.get())",
            "4",
        ),
        ("regs['src/lib/tasks.host.away'].kind", "\"func\""),
        ("regs['src/lib/tasks.host.default'].fn()", "\"default\""),
        (
            "regs['src/lib/tasks.host.save'].fn('y').row.secret",
            "\"HOSTONLY\"",
        ),
        (
            "(async () => { const out = []; for await (const v of regs['src/lib/tasks.host.ticks'].fn(3)) out.push(v); return out; })()",
            "[0,1,2]",
        ),
        ("'src/lib/tasks.host.unused' in regs", "false"),
    ] {
        assert_eq!(run(bundle, expression).to_string(), value, "{expression}");
    }
    let stub = overlay(&f, &code, "src/lib/tasks.host.ts");
    for has in [
        "export const count = __krateSig(\"src/lib/tasks.host.count\");",
        "export const ticks = (...a) => __krateStream(\"src/lib/tasks.host.ticks\", a);",
        "export const away = (...a) => __krateCall(\"src/lib/tasks.host.away\", a);",
        "export default __default;",
        "import { call as __krateCall, signal as __krateSignal, stream as __krateStream } from \"../../.krate/native/app.js\";",
    ] {
        assert!(stub.contains(has), "{has}\n{stub}");
    }
    assert!(
        !stub.contains("notCallable") && !stub.contains("HOSTONLY"),
        "{stub}"
    );
    let types = f.root().join(".krate/native/types/src/lib/tasks.host.d.ts");
    let types = std::fs::read_to_string(types).expect("declarations");
    assert!(
        types.contains("export declare const add: (...a: Parameters<typeof import(\"../../../../../src/lib/tasks.host\")[\"add\"]>) => Promise<"),
        "{types}"
    );
    // The map names the files of the project.
    let map = std::fs::read_to_string(&code.groups[0].map).expect("a map");
    let map: serde_json::Value = serde_json::from_str(&map).expect("json");
    let sources = map["sources"].as_array().expect("sources");
    assert!(
        sources.contains(&"src/lib/tasks.host.ts".into()),
        "{sources:?}"
    );
    let manifest = std::fs::read_to_string(f.root().join(".krate/native/host/manifest.json"));
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest.expect("written")).expect("json");
    assert_eq!(manifest["registered"][0]["id"], "src/lib/tasks.host.add");
    assert_eq!(manifest["groups"][0]["bundle"], "host.js");
}

#[test]
fn functions_that_are_cut_out_of_a_page() {
    let page = "import { readFile } from './files';
import { a, b as c, type T } from './names';
import './style.css';
@host
export async function load(name: string): Promise<string> {
  // caf\u{e9} }
  return readFile(name) + c;
}
export default function P() {
  const save = async (t: T) => { \"@host\"; return a + `}` + t; };
  const other = (x) => x + a;
  return <p onClick={() => save(load('x'))}>{other(1)}</p>;
}
";
    let f = app(&[
        ("src/pages/index.tsx", page),
        (
            "src/pages/files.ts",
            "export const readFile = (n: string) => 'read ' + n;\n",
        ),
        (
            "src/pages/names.ts",
            "export const a = 'A'; export const b = 'B'; export type T = string;\n",
        ),
        ("src/pages/style.css", ""),
    ]);
    let code = built(&f);
    assert_eq!(
        ids(&code),
        ["src/pages/index#load func", "src/pages/index#save func"]
    );
    assert_eq!((code.registered[0].line, code.registered[1].line), (5, 10));
    let bundle = &code.groups[0].bundle;
    assert_eq!(
        run(bundle, "regs['src/pages/index#load'].fn('n')"),
        "read nB"
    );
    assert_eq!(run(bundle, "regs['src/pages/index#save'].fn('t')"), "A}t");

    let ui = overlay(&f, &code, "src/pages/index.tsx");
    let lines: Vec<&str> = ui.lines().collect();
    assert!(
        !ui.contains("readFile") && !ui.contains("return a +"),
        "{ui}"
    );
    assert_eq!(
        lines[1], "import { a } from './names';",
        "nothing uses T: {ui}"
    );
    assert_eq!(
        lines[3],
        "export const load = (...a) => __krateCall(\"src/pages/index#load\", a);"
    );
    assert_eq!(
        lines[8], "export default function P() {",
        "every line keeps its number"
    );
    assert!(lines[9].contains("const save = (...a) => __krateCall(\"src/pages/index#save\", a);"));

    // A position in the bundle leads to the page.
    let map = std::fs::read_to_string(&code.groups[0].map).expect("a map");
    let map = oxc_sourcemap::SourceMap::from_json_string(&map).expect("a source map");
    let text = std::fs::read_to_string(bundle).expect("the bundle");
    let (line, at) = text
        .lines()
        .enumerate()
        .find_map(|(n, l)| Some((n as u32, l.find("return readFile(")? as u32)))
        .expect("the function");
    let table = map.generate_lookup_table();
    let token = map
        .lookup_source_view_token(&table, line, at)
        .expect("a token");
    assert_eq!(token.get_source(), Some("src/pages/index.tsx"));
    assert_eq!((token.get_src_line(), token.get_src_col()), (6, 2));
}

#[test]
fn what_cannot_be_cut_out() {
    for (text, says) in [
        (
            "@host\nexport default async function () { return 1; }\n",
            "anonymous default-exported",
        ),
        (
            "export function A() { const f = () => { '@host'; }; return <b onClick={f}/>; }\nexport function B() { const f = () => { '@host'; }; return <b onClick={f}/>; }\n",
            "two inline host functions named f",
        ),
        (
            "export function A() { const f = () => { '@host'; }, g = 1; return <b onClick={f}/>; }\n",
            "cannot split host function f",
        ),
    ] {
        let f = app(&[("src/pages/index.tsx", text)]);
        let e = build(&f).expect_err(says);
        assert!(e.len() == 1 && e[0].message.contains(says), "{e:#?}");
        assert_eq!(e[0].code.as_str(), "KR7191");
    }
}

#[test]
fn imports_that_host_code_does_not_have() {
    let f = app(&[
        (
            "src/db.host.ts",
            "export const LIMIT = 3;\nexport function list() {}\n",
        ),
        (
            "src/pages/index.tsx",
            "import { LIMIT, lisst } from '../db.host';\nexport default () => <p>{LIMIT}{lisst()}</p>;\n",
        ),
    ]);
    let e = build(&f).expect_err("both are wrong");
    assert_eq!(
        places(&e),
        [
            "KR7196 src/pages/index.tsx:1",
            "KR7195 src/pages/index.tsx:1"
        ]
    );
    assert!(
        e[1].hint.ends_with("a name it exports: list"),
        "{}",
        e[1].hint
    );
}

#[test]
fn parameters_that_are_no_data() {
    for (params, before, why) in [
        ("cb: () => void", "", "a function type"),
        ("o: { done: (n: number) => void }", "", "a function type"),
        ("el: HTMLElement", "", "the DOM type HTMLElement"),
        ("e: MouseEvent | null", "", "the DOM type MouseEvent"),
        ("fs: Array<() => void>", "", "a function type"),
        ("fs: readonly (() => void)[]", "", "a function type"),
        (
            "w: Widget",
            "class Widget { x = 1 }\n",
            "an instance of the class Widget",
        ),
        (
            "w: Far",
            "import { Far } from './far';\n",
            "an instance of the class Far",
        ),
        ("title: string, n?: number, tags: string[] = []", "", ""),
        ("t: Task", "interface Task { id: number }\n", ""),
        ("e: Event", "interface Event { id: number }\n", ""),
        ("x: Something", "", ""),
        ("m: Map<string, number>", "", ""),
        ("{ a, b }: { a: string; b: number }", "", ""),
    ] {
        let host = format!("{before}export async function f({params}) {{ return 1; }}\n");
        let f = app(&[
            ("src/f.host.ts", &*host),
            ("src/far.ts", "export class Far {}\n"),
            (
                "src/pages/index.tsx",
                "import { f } from '../f.host';\nexport default () => <p onClick={() => f(null as any)}>x</p>;\n",
            ),
        ]);
        match build(&f) {
            Ok(_) => assert_eq!(why, "", "{params}"),
            Err(e) => {
                assert_eq!(e.len(), 1, "{params}: {e:#?}");
                let line = 1 + before.lines().count();
                assert_eq!(places(&e), [format!("KR7190 src/f.host.ts:{line}")]);
                assert!(
                    !why.is_empty() && e[0].message.contains(why),
                    "{params}: {}",
                    e[0].message
                );
            }
        }
    }
}

#[test]
fn runtimes_and_islands() {
    let f = app(&[
        (
            "src/a.host.ts",
            "import { readFileSync } from 'fs';\nexport const a = () => readFileSync('x');\n",
        ),
        (
            "src/b.host.ts",
            "import sharp from 'sharp';\nexport const b = () => sharp();\n",
        ),
        ("src/c.host.ts", "export const c = () => 1;\n"),
        (
            "node_modules/sharp/package.json",
            r#"{"name":"sharp","main":"i.js"}"#,
        ),
        (
            "node_modules/sharp/i.js",
            "'use strict';\nmodule.exports = () => require('path').sep;\n",
        ),
        (
            "src/pages/index.tsx",
            "import { a } from '../a.host';\nimport { b } from '../b.host';\nimport { c } from '../c.host';\nexport default () => <p>{[a, b, c].join()}</p>;\n",
        ),
    ]);
    // QuickJS has no modules of Node.
    let e = build(&f).expect_err("no built-ins");
    assert_eq!(
        places(&e),
        ["KR7230 node_modules/sharp/i.js:2", "KR7230 src/a.host.ts:1"]
    );
    assert!(
        e[0].message
            .contains("the package sharp, which uses the Node built-in \"node:path\"")
    );
    assert!(
        e[1].hint.contains("add { \"src/a.host.ts\": \"node\" }"),
        "{}",
        e[1].hint
    );

    let islands = |f: Files, all: &[(&str, &str)]| {
        let all = all.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
        let all = krate_config::gotype::GoMap(Some(all.collect()));
        f.with(|c| {
            let native: &mut NativeConfig = c.native.get_or_insert_default();
            native.host.islands = all;
        })
    };
    let f = islands(
        f,
        &[("sharp", "bun"), ("src/a*", "node"), ("nothing", "node")],
    );
    let code = built(&f);
    assert_eq!(places(&code.warnings), ["KR7232 krate.config.ts:1"]);
    let groups: Vec<String> = code
        .groups
        .iter()
        .map(|g| {
            format!(
                "{} {} {}",
                g.runtime, g.registered[0].id, g.registered[0].runtime
            )
        })
        .collect();
    assert_eq!(
        groups,
        [
            "bun src/b.host.b bun",
            "node src/a.host.a node",
            "quickjs src/c.host.c "
        ]
    );
    let node = std::fs::read_to_string(&code.groups[1].bundle).expect("a bundle");
    assert!(
        node.contains("\"node:fs\"") && node.contains("import.meta.url"),
        "{node}"
    );
    assert!(node.ends_with("//# sourceMappingURL=host.mjs.map\n"));

    let f = islands(f, &[("src/b.host.ts", "node"), ("sharp", "bun")]);
    let e = build(&f).expect_err("two runtimes for one function");
    assert_eq!(places(&e)[0], "KR7231 src/b.host.ts:2");
}

#[test]
fn functions_that_run_while_the_app_is_built() {
    let page = |call: &str| {
        format!(
            "import {{ stamp }} from '../build.host';
@build
function twice(n: number) {{ return {{ n: n * 2, list: [n] }}; }}
export default () => <p>{{stamp({{ b: 1, a: 'x' }})}}{{twice(2).n}}{{{call}}}</p>;
"
        )
    };
    let host = "@build\nexport async function stamp(o: object) { return JSON.stringify(o) + '!'; }\n@build\nexport function wrong(kind: string) { return kind === 'date' ? new Date(0) : kind === 'throw' ? missing() : new Promise(() => {}); }\n";
    let f = |call: &str| {
        app(&[
            ("src/pages/index.tsx", &*page(call)),
            ("src/build.host.ts", host),
        ])
    };
    let good = f("twice(2).n");
    let code = built(&good);
    assert!(
        code.registered.is_empty(),
        "nothing of it is called at run time"
    );
    assert_eq!(
        code.baked
            .get("src/build.host.stamp", r#"[{"a":"x","b":1}]"#),
        Some(r#""{\"b\":1,\"a\":\"x\"}!""#)
    );
    assert_eq!(
        code.baked.get("src/pages/index#twice", "[2]"),
        Some(r#"{"n":4,"list":[2]}"#)
    );
    let ui = overlay(&good, &code, "src/pages/index.tsx");
    let calls: Vec<&str> = code.calls.iter().map(|c| &ui[c.range.clone()]).collect();
    assert_eq!(calls, ["stamp({ b: 1, a: 'x' })", "twice(2)", "twice(2)"]);
    assert!(
        ui.contains("const twice = (...a) => __krateBaked(\"src/pages/index#twice\", a);"),
        "{ui}"
    );
    let mut code = code;
    let out = good.root().join(".krate/native");
    code.finish(&good.project(), &out).expect("written");
    let ui = overlay(&good, &code, "src/pages/index.tsx");
    let last = ui.lines().nth(3).expect("the page");
    assert_eq!(
        last,
        r#"export default () => <p>{("{\"b\":1,\"a\":\"x\"}!")}{({"n":4,"list":[2]}).n}{({"n":4,"list":[2]}).n}</p>;"#
    );
    let client = std::fs::read_to_string(out.join("app.js")).expect("the client");
    assert!(client.contains(r#""[2]": {"n":4,"list":[2]}"#), "{client}");

    let import = |call: &str| page(call).replace("{ stamp }", "{ stamp, wrong }");
    for (call, code, says) in [
        (
            "stamp(Date.now())",
            "KR7240",
            "argument 1 of the call to build function stamp",
        ),
        (
            "[1].map(twice)",
            "KR7241",
            "twice is a build function and must be called directly",
        ),
        (
            "wrong('date')",
            "KR7243",
            "the result is Date, not plain data",
        ),
        ("wrong('throw')", "KR7242", "wrong(\"throw\") failed: "),
        ("wrong('hang')", "KR7242", "the promise never settled"),
    ] {
        let f = app(&[
            ("src/pages/index.tsx", &*import(call)),
            ("src/build.host.ts", host),
        ]);
        let e = build(&f).expect_err(call);
        assert!(
            e.len() == 1 && e[0].message.contains(says),
            "{call}: {e:#?}"
        );
        assert_eq!(e[0].code.as_str(), code, "{call}");
    }
}

#[test]
fn go_files_the_ui_imports() {
    let f = app(&[
        (
            "src/lib/tasks.go",
            "package lib\n\nfunc List() []string { return nil }\n",
        ),
        (
            "src/pages/index.tsx",
            "import { List, Count } from '../lib/tasks.go';\nimport * as all from '../lib/tasks.go';\nexport default () => <p onClick={() => List(1)}>{Count()}{all.x}</p>;\n",
        ),
    ]);
    let code = built(&f);
    assert!(
        code.groups.is_empty() && code.overlays.is_empty(),
        "no TypeScript host code"
    );
    let [named, all] = &code.go[..] else {
        panic!("{:#?}", code.go)
    };
    assert_eq!(named.names, ["List", "Count"]);
    assert!(named.file.ends_with("src/lib/tasks.go") && !named.namespace && all.namespace);
    let uses: Vec<(&str, i64)> = named
        .uses
        .iter()
        .map(|u| (&*u.what.name, u.at.line))
        .collect();
    assert_eq!(uses, [("List", 3), ("Count", 3)]);
    assert_eq!(Kind::Func.as_str(), "func");
}

#[test]
fn what_quickjs_does_not_have() {
    let f = app(&[
        (
            "src/a.host.ts",
            "export const a = () => new CustomEvent('x');
export const b = () => (typeof WebAssembly === 'undefined' ? null : WebAssembly.compile);
export const c = () => 'navigator' in globalThis && navigator.language;
export const d = () => { const navigator = { language: 'x' }; return navigator.language; };
export const e = () => [new CustomEvent('y'), new URL('x:y')];
",
        ),
        (
            "src/pages/index.tsx",
            "import * as all from '../a.host';\nexport default function P() {\n  const f = () => {\n    '@host';\n    return navigator.language;\n  };\n  return <p onClick={f}>{all.a()}</p>;\n}\n",
        ),
    ]);
    let code = built(&f);
    let mut told = places(&code.warnings);
    told.sort();
    assert_eq!(
        told,
        ["KR7193 src/a.host.ts:1", "KR7193 src/pages/index.tsx:5"],
        "{:#?}",
        code.warnings
    );
    assert!(code.warnings.iter().all(Diagnostic::is_warning));
}
