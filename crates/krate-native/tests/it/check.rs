//! Where host code is, and what a native build cannot do. The cases are those
//! of `native_test.go` and `target_test.go`, and some that Go has no test for.

use krate_config::Config;
use krate_native::placement::{Source, analyze};
use krate_native::target;

use crate::common::{files, places};

const DB: &str = "export async function addTask(title: string) { return title; }\nexport function listTasks() { return []; }\n";
const PAGE: &str = "export default function P() { return <div/>; }\n";

type Change = fn(&mut Config);
/// The files, what the config has, and a part of the message.
type Case<'c> = (&'c [(&'c str, &'c str)], Change, &'c str);

fn same(_: &mut Config) {}

#[test]
fn everything_that_marks_host_code() {
    let f = files(&[
        ("src/a.ts", "// @host\nexport function a() {}\nfunction own() {}\nexport { own };\n"),
        ("src/b.host.ts", "export const b = async () => 1;\n"),
        ("src/c.ts", "export function c() {}\nexport function other() {}\n"),
        ("src/d.ts", "export function d() {}\n"),
        ("lib/e.ts", "export function e() {}\n"),
        ("src/f.go", "package f\n\nfunc Hello(name string) string { return name }\nfunc hidden() {}\nfunc Many[T any](t T) {}\nfunc (x X) Method() {}\n"),
        ("src/f_test.go", "package f\nfunc Test() {}\n"),
        (
            "src/g.tsx",
            "@host\nexport async function one() { return 1; }\n@build\nfunction two() {}\nconst three = () => {\n  '@host';\n  return 3;\n};\nexport function ui() { return <b/>; }\n",
        ),
        ("src/h.ts", "export function plain() {}\n"),
    ])
    .with(|c| {
        c.host_functions = vec!["c".into(), "src/d.ts".into(), "nobody".into()];
        c.host_dirs = vec!["lib".into()];
    });
    let p = analyze(&f.project());
    assert!(p.errors.is_empty(), "{:#?}", p.errors);
    assert_eq!(
        p.warnings,
        ["hostFunctions entry \"nobody\" matches no function"]
    );
    let told: Vec<String> = p
        .modules
        .iter()
        .map(|m| {
            let funcs: Vec<String> = m
                .funcs
                .iter()
                .map(|f| {
                    let flags = [
                        (f.exported, " exported"),
                        (f.inline, " inline"),
                        (f.build, " build"),
                    ];
                    let flags: String = flags
                        .iter()
                        .filter(|(on, _)| *on)
                        .map(|(_, n)| *n)
                        .collect();
                    format!("{}:{} {}{flags}", f.name, f.line, f.source.as_str())
                })
                .collect();
            format!(
                "{} {:?}: {}",
                m.rel,
                m.whole.map(Source::as_str),
                funcs.join(", ")
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            "lib/e.ts Some(\"hostDirs\"): e:1 hostDirs exported",
            "src/a.ts Some(\"directive\"): a:2 directive exported, own:3 directive exported",
            "src/b.host.ts Some(\"file name\"): b:1 file name exported",
            "src/c.ts None: c:1 hostFunctions exported inline",
            "src/d.ts Some(\"hostFunctions\"): d:1 hostFunctions exported",
            "src/f.go Some(\"go file\"): Hello:3 go file exported, Many:5 go file exported",
            "src/g.tsx None: one:2 decorator exported inline, two:4 decorator inline build, three:5 body string inline",
        ]
    );
}

/// The build cuts these texts out of a module.
#[test]
fn the_range_of_a_function() {
    let text = "// caf\u{e9}\n@host\nexport async function one() { return `}`; }\nexport const two = () => { \"@host\"; return /}/; };\nfunction Ui() {\n  const three = (x) => { '@host'; return x; };\n  return <b onClick={three}/>;\n}\n";
    let f = files(&[("src/a.tsx", text)]);
    let p = analyze(&f.project());
    let cut: Vec<&str> = p.modules[0]
        .funcs
        .iter()
        .map(|f| &text[f.range.clone()])
        .collect();
    assert_eq!(
        cut,
        [
            "@host\nexport async function one() { return `}`; }",
            "export const two = () => { \"@host\"; return /}/; };",
            "const three = (x) => { '@host'; return x; };",
        ]
    );
}

#[test]
fn two_sources_that_disagree() {
    let serve: Change = |c| {
        c.host_dirs = vec!["src/host".into()];
        c.server_dirs = vec!["src/host".into()];
    };
    let run: Change = |c| {
        c.host_dirs = vec!["src/host".into()];
        c.runtime_dirs = vec!["src/host".into()];
    };
    let listed: Change = |c| {
        c.host_functions = vec!["src/a.ts".into()];
        c.runtime_components = vec!["a".into()];
    };
    let cases: [(&str, String, Change, &str); 12] = [
        (
            "src/a.ts",
            format!("// @host\n// @server\n{DB}"),
            same,
            "@server",
        ),
        (
            "src/a.ts",
            format!("// @host\n// @runtime\n{DB}"),
            same,
            "@runtime",
        ),
        (
            "src/a.host.ts",
            format!("// @server\n{DB}"),
            same,
            "@server",
        ),
        (
            "src/a.host.ts",
            DB.into(),
            |c| c.server_components = vec!["a.host".into()],
            "serverComponents",
        ),
        ("src/host/a.ts", DB.into(), serve, "serverDirs"),
        ("src/host/a.ts", DB.into(), run, "runtimeDirs"),
        ("src/a.ts", DB.into(), listed, "runtimeComponents"),
        (
            "src/a.ts",
            "// @host\n@server\nexport default function A() { return 1; }\n".into(),
            same,
            "default export",
        ),
        (
            "src/g/a.go",
            "package g\n\nfunc F() {}\n".into(),
            |c| c.server_dirs = vec!["src/g".into()],
            "serverDirs",
        ),
        (
            "src/a.tsx",
            "@host\nexport async function a() { \"@build\"; }\n".into(),
            same,
            "disagree",
        ),
        (
            "src/a.tsx",
            "@client\nexport function a() { return 1; }\n".into(),
            |c| c.host_functions = vec!["a".into()],
            "makes it a client function",
        ),
        (
            "src/a.tsx",
            "@host\nexport function A() { return <b/>; }\n".into(),
            same,
            "is a component",
        ),
    ];
    for (path, text, change, says) in cases {
        let f = files(&[(path, &*text)]).with(change);
        let errors = analyze(&f.project()).errors;
        let found = errors.iter().any(|e| {
            let code = if says == "is a component" {
                "KR7171"
            } else {
                "KR7170"
            };
            e.code.as_str() == code && e.message.contains(says) && !e.hint.is_empty()
        });
        assert!(found, "{path} {text:?}: {errors:#?}");
    }
}

#[test]
fn an_inline_function_cannot_use_what_is_around_it() {
    let f = files(&[(
        "src/a.tsx",
        r#"import { createSignal } from "@krate/runtime";
import { save } from "./db";
const LIMIT = 3;
export default function Todo(props) {
  const [count, setCount] = createSignal(0);
  let local = 1;
  async function add(title) {
    "@host";
    return save(title, count(), LIMIT, count());
  }
  const bad2 = async (t) => { "@host"; const count = 1; local = t + count; return add(t); };
  return <button onClick={() => add("x")}>{count()}</button>;
}
"#,
    )]);
    let p = analyze(&f.project());
    assert_eq!(
        places(&p.errors),
        ["KR7172 src/a.tsx:9", "KR7172 src/a.tsx:11"]
    );
    assert!(p.errors[0].message.contains("add uses count,"));
    assert!(p.errors[1].message.contains("bad2 uses local,"));
    assert!(
        p.errors[0]
            .hint
            .contains("pass the value as an argument, e.g. add(..., count)")
    );
}

/// A mark in a file that does not parse is not lost.
#[test]
fn errors_of_syntax_in_host_code() {
    let f = files(&[
        ("src/a.host.ts", "export function a( {\n"),
        ("src/b.ts", "export function b( {\n"),
    ]);
    let errors = analyze(&f.project()).errors;
    assert!(
        !errors.is_empty() && errors.iter().all(|e| e.file == "src/a.host.ts"),
        "{errors:#?}"
    );
}

#[test]
fn what_needs_a_server() {
    let f = files(&[
        ("src/middleware.ts", ""),
        ("src/api/tasks.ts", DB),
        ("src/api/_shared.ts", DB),
        // Of the site that the project also is.
        ("src/api/rusty.rs", "pub fn GET() {}\n"),
        ("src/api/a_test.go", "package a\n"),
        ("src/pages/a.tsx", "export const dynamic = \"force-dynamic\";\nexport const revalidate = 60;\nexport default () => <p/>;\n"),
        ("src/pages/b.tsx", "export const revalidate = false;\nexport const config = { ssr: true, isr: false, revalidate: 5 };\nexport default () => <p/>;\n"),
        ("src/pages/c.tsx", "export default async function C() { return <p/>; }\n"),
        ("src/pages/d.tsx", "@server\nexport default async function D() { return <p/>; }\n"),
        ("src/actions.ts", "\"use server\";\nexport async function act() {}\n"),
        ("src/e.tsx", "export function E() { async function go() { \"use server\"; } return <b onClick={go}/>; }\n"),
        ("src/f.runtime.tsx", PAGE),
        ("src/g.tsx", "@runtime\nexport default function G() { return <p/>; }\n"),
        ("src/ok.tsx", PAGE),
    ])
    .with(|c| {
        c.ssr.streaming = true;
        c.ppr = true;
        c.runtime_components = vec!["X".into()];
        c.runtime_dirs = vec!["src/run".into()];
    });
    let mut found = places(&target::check(&f.project()));
    found.dedup();
    assert_eq!(
        found,
        [
            "KR7174 krate.config.ts:1",
            "KR7177 krate.config.ts:1",
            "KR7176 src/middleware.ts:1",
            "KR7178 src/actions.ts:1",
            "KR7175 src/api/tasks.ts:1",
            "KR7178 src/e.tsx:1",
            "KR7177 src/f.runtime.tsx:1",
            "KR7177 src/g.tsx:1",
            "KR7177 src/g.tsx:2",
            "KR7174 src/pages/a.tsx:1",
            "KR7174 src/pages/a.tsx:2",
            "KR7174 src/pages/b.tsx:2",
            "KR7177 src/pages/c.tsx:1",
        ]
    );
}

#[test]
fn a_web_build_has_no_host_code() {
    let decorated = format!("@host\nexport async function a() {{}}\n{PAGE}");
    let in_body = format!("export async function a() {{ \"@host\"; }}\n{PAGE}");
    let comment = format!("// @host\n{DB}");
    let cases: [Case<'_>; 6] = [
        (&[("src/a.tsx", &decorated)], same, "a is marked @host"),
        (&[("src/a.tsx", &in_body)], same, "a is marked @host"),
        (&[("src/a.ts", &comment)], same, "the `// @host` comment"),
        (&[("src/a.host.ts", DB)], same, "the `.host` file name"),
        (
            &[],
            |c| c.host_functions = vec!["a".into()],
            "hostFunctions",
        ),
        (&[], |c| c.host_dirs = vec!["src/host".into()], "hostDirs"),
    ];
    for (all, change, says) in cases {
        let f = files(all).with(change);
        let errors = target::check_web_build(&f.project());
        assert_eq!(errors.len(), 1, "{says}: {errors:#?}");
        let e = &errors[0];
        assert!(e.message.contains(says) && e.hint.contains("only runs in a native build"));
        assert_eq!(e.code.as_str(), "KR7173");
    }
    let clean = files(&[("src/a.tsx", PAGE), ("src/b.go", "package b\n")]);
    assert!(target::check_web_build(&clean.project()).is_empty());
}

#[test]
fn native_plugins_belong_to_the_go_version() {
    let f = files(&[("src/pages/index.tsx", PAGE)]).with(|c| {
        let native = c.native.get_or_insert_default();
        native.plugins = vec!["./native-plugins/system-info".into()];
    });
    let found = target::check(&f.project());
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code.as_str(), "KR7256");
    assert!(found[0].hint.contains("src/lib/*.go"));
}
