//! The permissions that code needs. The cases are those of
//! `capability/capability_test.go`.

use krate_native::capability::{Needs, covers};
use krate_native::features;
use krate_native::placement::analyze;

use crate::common::{files, places};

const PAGE: (&str, &str) = (
    "src/pages/index.tsx",
    "export default function Page() { return <div/>; }\n",
);

fn needs(all: &[(&str, &str)]) -> Needs {
    let f = files(all);
    let project = f.project();
    Needs::of(&project, &analyze(&project))
}

#[test]
fn a_namespace_is_its_members_or_everything() {
    let page = |use_of: &str| {
        format!(
            "import * as clip from \"@krate/app/clipboard\";\n{use_of};\nexport default function Page() {{ return <div/>; }}\n"
        )
    };
    let of = |use_of: &str| needs(&[("src/pages/index.tsx", &page(use_of))]).permissions();
    assert_eq!(of("use(clip)"), ["clipboard", "clipboard:read"]);
    assert_eq!(of("clip.writeText('x')"), ["clipboard"]);
    // Another thing of the same name.
    assert_eq!(
        of("clip.writeText('x'); ((clip) => clip)(1)"),
        ["clipboard"]
    );
    assert!(of("1").is_empty());
}

#[test]
fn host_modules_and_ids_in_texts() {
    let n = needs(&[
        PAGE,
        (
            "src/lib/notes.host.ts",
            "import { secretGet } from \"@krate/app/os\";\nexport async function token() { return secretGet(\"t\"); }\n",
        ),
        (
            "src/lib/raw.ts",
            "import { call } from \"@krate/app\";\nexport const x = () => call(\"krate/tray.Set\", []);\nexport const y = (op: string) => call(\"krate/shortcut.\" + op, []);\n",
        ),
    ]);
    assert_eq!(n.permissions(), ["os:secrets.read", "shortcut", "tray"]);
    let [secret] = &n.0["os:secrets.read"][..] else {
        panic!("{n:#?}")
    };
    assert!(secret.host && secret.file == "src/lib/notes.host.ts" && secret.line == 1);
    let [tray] = &n.0["tray"][..] else {
        panic!("{n:#?}")
    };
    assert!(!tray.host && tray.line == 2 && tray.symbol == "krate/tray.Set");
}

#[test]
fn what_counts_as_a_use() {
    let n = needs(&[
        PAGE,
        (
            "src/a.ts",
            "import type { KV } from \"@krate/app/clipboard\";\nexport type X = KV;\n",
        ),
        (
            "src/b.ts",
            "// call(\"krate/tray.Set\")\nexport const b = 1;\n",
        ),
    ]);
    assert!(n.permissions().is_empty(), "{n:#?}");
    let n = needs(&[
        PAGE,
        ("src/a.ts", "export * from \"@krate/app/clipboard\";\n"),
    ]);
    assert_eq!(n.permissions(), ["clipboard", "clipboard:read"]);
    let n = needs(&[
        PAGE,
        (
            "src/a.ts",
            "export const a = async (op: string) => { await import('@krate/app/tray'); return `krate/shortcut.${op}`; };\n",
        ),
    ]);
    assert_eq!(n.permissions(), ["shortcut", "tray"]);
}

#[test]
fn what_the_config_allows() {
    let mut n = needs(&[
        PAGE,
        (
            "src/a.ts",
            "import { readFile, writeFile } from \"@krate/app/fs\";\nexport const a = [readFile, writeFile];\n",
        ),
    ]);
    n.add_webview(&features::scan("app.js", "navigator.geolocation"));
    assert_eq!(n.permissions(), ["fs", "location"], "fs implies fs:read");
    let list = |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).into()).collect() };
    assert!(n.refused(&[]).is_empty());
    assert!(n.refused(&list(&["fs", "location"])).is_empty());
    let refused = n.refused(&list(&["fs:read"]));
    assert_eq!(places(&refused), ["KR7210 src/a.ts:1", "KR7210 app.js:1"]);
    assert!(covers(&list(&["fs"]), "fs:read") && !covers(&list(&["fs:read"]), "fs"));
    let report = n.report(&list(&["fs"]));
    assert_eq!(
        report,
        "permissions: 2 (derived from the code)\n  fs\n    src/a.ts:1  writeFile from @krate/app/fs\n    src/a.ts:1  readFile from @krate/app/fs\n  location\n    app.js:1  navigator.geolocation\nallowlist: fs\n"
    );
}
