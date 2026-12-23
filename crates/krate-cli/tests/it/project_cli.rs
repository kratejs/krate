//! `krate inspect`, `doctor` and the help of the project commands, as Go
//! prints them.

use std::path::{Path, PathBuf};
use std::process::Command;

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn krate(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_krate-rs"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), strip_ansi(&text))
}

/// The text without terminal colour sequences.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[test]
fn help_of_the_project_commands() {
    let dir = tempfile::tempdir().unwrap();
    for (cmd, first) in [
        ("inspect", "Usage: krate inspect [dir] [--json]"),
        ("doctor", "Usage: krate doctor [dir] [--fix]"),
        (
            "clean",
            "Usage: krate clean [dir] [--dist | --cache | --all]",
        ),
        ("info", "Usage: krate info [dir] [--config <path>] [--json]"),
    ] {
        let (code, out) = krate(dir.path(), &[cmd, "--help"]);
        assert_eq!(code, 0, "{cmd}: {out}");
        assert!(out.starts_with(first), "{cmd}: {out}");
    }
}

/// The site graph: dependencies and dependents of each route, its
/// params, the nearest status pages, the dynamic routes with no page and
/// the file index.
#[test]
fn inspect_prints_the_site_graph() {
    if !repo()
        .join("packages/runtime/dist/krate-features.json")
        .is_file()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "src/pages/_layout.tsx",
        "export default function L({ children }) { return <main>{children}</main>; }\n",
    );
    write(
        root,
        "src/pages/index.tsx",
        "import { title } from '../lib/title';\nexport default function H() { return <h1>{title}</h1>; }\n",
    );
    write(root, "src/lib/title.ts", "export const title = 'Home';\n");
    write(
        root,
        "src/pages/404.tsx",
        "export default function N() { return <p>missing</p>; }\n",
    );
    // Its params come from a collection with no entries: no page is built.
    write(
        root,
        "src/pages/blog/[slug].tsx",
        "export function generateStaticParams() { return []; }\nexport const dynamicParams = false;\nexport default function P(props) { return <p>{props.params.slug}</p>; }\n",
    );
    write(
        root,
        "src/pages/video/[id].tsx",
        "export function generateStaticParams() { return [{ id: 'a' }]; }\nexport const dynamicParams = true;\nexport default function V(props) { return <p>{props.params.id}</p>; }\n",
    );
    let link = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &link).unwrap();
    let (code, out) = krate(root, &["inspect", "--json"]);
    assert_eq!(code, 0, "{out}");
    let doc: serde_json::Value = serde_json::from_str(&out[out.find('{').unwrap()..]).unwrap();
    let routes = doc["routes"].as_array().unwrap();
    let by = |r: &str| {
        routes
            .iter()
            .find(|x| x["route"] == r)
            .unwrap_or_else(|| panic!("{r}: {out}"))
    };
    let home = by("/");
    assert_eq!(home["notFound"], "src/pages/404.tsx");
    let deps: Vec<&str> = home["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d.as_str())
        .collect();
    for d in [
        "src/pages/index.tsx",
        "src/pages/_layout.tsx",
        "src/lib/title.ts",
    ] {
        assert!(deps.contains(&d), "{deps:?}");
    }
    assert_eq!(
        home["dependents"],
        serde_json::json!(["src/pages/index.tsx"])
    );
    assert_eq!(by("/video/[id]")["params"], serde_json::json!(["id"]));
    let blog = by("/blog/[slug]");
    assert_eq!(blog["built"], false);
    assert_eq!(blog["params"], serde_json::json!(["slug"]));
    assert_eq!(
        routes.last().unwrap()["route"],
        "/blog/[slug]",
        "unbuilt routes come last"
    );
    assert_eq!(
        doc["segments"],
        serde_json::json!([{"dir": "/", "notFound": "src/pages/404.tsx"}])
    );
    assert_eq!(
        doc["files"]["src/lib/title.ts"],
        serde_json::json!(["src/pages/index.tsx"])
    );
    let (_, text) = krate(root, &["inspect"]);
    assert!(
        text.contains("/blog/[slug]") && text.contains("(unbuilt)"),
        "{text}"
    );
    assert!(text.contains("1 segment page dir(s)"), "{text}");
    let (_, doctor) = krate(root, &["doctor"]);
    if doctor.contains("+ node       v") {
        assert!(
            doctor.contains("+ node       available (API/SSR sidecar + generateStaticParams)"),
            "{doctor}"
        );
    }
}

/// doctor reports the Go toolchain for Go API routes (src/api/*.go), their
/// count and the module's Go version, as Go does; Go components are not
/// part of krate-rs.
#[test]
fn doctor_reports_go_api_routes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "src/pages/index.tsx",
        "export default function H() { return <h1>x</h1>; }\n",
    );
    write(root, "src/api/hello.go", "package api\n");
    write(root, "src/api/_skip.go", "package api\n");
    write(root, "go.mod", "module example.com/site\n\ngo 1.26.1\n");
    let (_, out) = krate(root, &["doctor"]);
    assert!(
        out.contains("go api       1 file(s) under src/api"),
        "{out}"
    );
    assert!(out.contains("go.mod       go 1.26.1"), "{out}");
    let has_go = Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success());
    if has_go {
        assert!(
            out.contains("+ go         available (Go API routes)"),
            "{out}"
        );
    } else {
        assert!(
            out.contains("- go         not found (optional; only for src/api/*.go)"),
            "{out}"
        );
    }
    assert!(!out.contains("components"), "{out}");
}

/// doctor names cargo and its version for Rust API routes, and writes the
/// Cargo.toml an editor needs, never over one that is there. A handler with
/// a private type is explained at its line.
#[test]
fn doctor_and_build_help_with_rust_api_routes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "src/pages/index.tsx",
        "export default function H() { return <h1>x</h1>; }\n",
    );
    let (_, out) = krate(root, &["doctor"]);
    assert!(!out.contains("rust api"), "{out}");
    write(
        root,
        "src/api/a.rs",
        "async fn GET() -> &'static str { \"\" }\n",
    );
    write(root, "src/api/_b.rs", "");
    let (code, out) = krate(root, &["doctor"]);
    assert!(
        out.contains("rust api     1 file(s) under src/api"),
        "{out}"
    );
    assert!(out.contains("! Cargo.toml none"), "{out}");
    if krate_build::rustapi::cargo_version(root).is_ok() {
        assert!(
            out.contains("+ cargo      available (Rust API routes)\n             cargo 1."),
            "{out}"
        );
    } else {
        assert_eq!(code, 1);
        assert!(out.contains("x cargo"), "{out}");
    }
    let (_, out) = krate(root, &["doctor", "--fix"]);
    assert!(out.contains("+ Cargo.toml: written"), "{out}");
    let manifest = || std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert_eq!(manifest(), krate_build::rustapi::STARTER);
    write(root, "Cargo.toml", "[package]\nname = \"mine\"\n");
    let (_, out) = krate(root, &["doctor", "--fix"]);
    assert!(
        out.contains("+ Cargo.toml") && !out.contains("written"),
        "{out}"
    );
    assert!(manifest().contains("mine"));

    let runtime = repo().join("packages/runtime");
    if !runtime.join("dist/krate-features.json").is_file() {
        return;
    }
    std::fs::create_dir_all(root.join("node_modules/@krate")).unwrap();
    krate_diag::paths::link_dir(runtime, root.join("node_modules/@krate/runtime")).unwrap();
    let (code, out) = krate(root, &["build"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("the handler GET is private\n") && out.contains("a.rs:1:10\n"),
        "{out}"
    );
}

#[test]
fn static_batches_match_single_build_and_never_publish_partial_pages() {
    let runtime = repo().join("packages/runtime");
    if !runtime.join("dist/krate-features.json").is_file() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("node_modules/@krate")).unwrap();
    krate_diag::paths::link_dir(runtime, root.join("node_modules/@krate/runtime")).unwrap();
    write(
        root,
        "src/pages/index.tsx",
        "export default function Page(){return <main>Home</main>}",
    );
    write(
        root,
        "src/pages/row/[id].tsx",
        r#"export function generateStaticParams(){return Array.from({length:17},(_,i)=>({id:"r"+i}))}
export default function Page({params}){return <main><b>{params.id}</b><p>{"abc".repeat(500)}</p></main>}"#,
    );
    let run = |size: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_krate-rs"));
        cmd.current_dir(root)
            .arg("build")
            .env_remove("KRATE_STATIC_BATCH_SIZE");
        if !size.is_empty() {
            cmd.env("KRATE_STATIC_BATCH_SIZE", size);
        }
        cmd.output().unwrap()
    };
    let single = run("");
    assert!(single.status.success(), "{single:?}");
    std::fs::rename(root.join("dist"), root.join("first")).unwrap();
    let batch = run("4");
    assert!(batch.status.success(), "{batch:?}");
    for file in ["index.html", ".krate/manifest.json", ".krate/publish.json"] {
        assert_eq!(
            std::fs::read(root.join("first").join(file)).unwrap(),
            std::fs::read(root.join("dist").join(file)).unwrap()
        );
    }
    for i in 0..17 {
        for suffix in ["", ".gz", ".br"] {
            let file = format!("row/r{i}/index.html{suffix}");
            assert_eq!(
                std::fs::read(root.join("first").join(&file)).unwrap(),
                std::fs::read(root.join("dist").join(&file)).unwrap()
            );
        }
    }
    let snapshot = std::fs::read(root.join("dist/.krate/manifest.json")).unwrap();
    write(
        root,
        "src/pages/index.tsx",
        "export default function Page(){return <main>changed</main>}",
    );
    write(
        root,
        "src/pages/zzz.tsx",
        "export default function Page(){return <main>}",
    );
    for size in ["4", "0", "invalid"] {
        assert!(!run(size).status.success());
        assert_eq!(
            snapshot,
            std::fs::read(root.join("dist/.krate/manifest.json")).unwrap()
        );
        assert!(
            std::fs::read_to_string(root.join("dist/index.html"))
                .unwrap()
                .contains("Home")
        );
    }
}

/// A build that its quality gates stop says which finding on which page.
#[test]
fn a_build_names_the_checks_that_stop_it() {
    let runtime = repo().join("packages/runtime");
    if !runtime.join("dist/krate-features.json").is_file() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("node_modules/@krate")).unwrap();
    krate_diag::paths::link_dir(runtime, root.join("node_modules/@krate/runtime")).unwrap();
    write(
        root,
        "krate.config.ts",
        "export default { checks: { failOn: 'warn' } };",
    );
    write(
        root,
        "src/pages/index.tsx",
        "export default function Page() { return <main><h1>Home</h1><a href=\"#gone\">x</a></main>; }",
    );
    let (code, out) = krate(root, &["build"]);
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("a11y/broken-anchor") && out.contains("#gone"),
        "{out}"
    );
    assert!(!root.join("dist/index.html").exists());
}

/// Host code runs in a native build only. The build stops before it writes
/// anything, and names the place.
#[test]
fn a_web_build_refuses_host_code() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "src/pages/index.tsx",
        "@host\nexport async function save() { return 1; }\nexport default function Page() { return <main>Home</main>; }\n",
    );
    for args in [&["build"][..], &["check"], &["deploy", "--target", "node"]] {
        let (code, out) = krate(root, args);
        assert_ne!(code, 0, "{args:?}: {out}");
        assert!(
            out.contains("save is marked @host") && out.contains("krate native"),
            "{args:?}: {out}"
        );
        assert!(!root.join("dist").exists(), "{args:?}");
    }
}
