//! Go's cmd/krate migratecmd tests: the dry-run preflight block, --json and
//! --report, and --verify refusing to write when @krate packages are missing.

use std::path::Path;
use std::process::Command;

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn krate(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_krate-rs"))
        .args(args)
        .env("KRATE_OFFLINE_FONTS", "1")
        .output()
        .unwrap();
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), s)
}

#[test]
fn migrate_nextjs_preflight_dry_run_json_and_report() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"dependencies":{"next":"15.0.0"}}"#,
    );
    write(
        root,
        "pages/index.tsx",
        "export default function Home() { return <main>Home</main>; }",
    );
    write(
        root,
        "pages/posts.tsx",
        "export async function getStaticProps() { return { props: {} }; }\nexport default function Posts() { return <main>Posts</main>; }",
    );
    write(
        root,
        "pages/about.tsx",
        "export default function About() { return <main>About</main>; }",
    );
    let r = root.to_str().unwrap();

    let (code, out) = krate(&["migrate", "nextjs", r]);
    assert_eq!(code, 0, "{out}");
    let (pf, plan) = (
        out.find("Preflight:").unwrap(),
        out.find("Planned files:").unwrap(),
    );
    assert!(pf < plan, "{out}");
    for want in [
        "routes: 3 total, 2 auto (67%), 1 manual",
        "blockers:",
        "1. getStaticProps - 1 file, 1 route (pages/posts.tsx)",
        "advisory:",
        "1. install updated dependencies - 1 file (package.json)",
    ] {
        assert!(out.contains(want), "dry run missing {want:?}:\n{out}");
    }

    let (code, json_out) = krate(&["migrate", "nextjs", r, "--json"]);
    assert_eq!(code, 0, "{json_out}");
    let v: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    for key in [
        "root",
        "framework",
        "files",
        "routes",
        "manual",
        "preflight",
    ] {
        assert!(v.get(key).is_some(), "--json missing key {key}");
    }
    let pfj = &v["preflight"];
    assert_eq!(
        (
            pfj["routes"]["total"].as_i64(),
            pfj["routes"]["auto"].as_i64(),
            pfj["routes"]["autoPercent"].as_i64()
        ),
        (Some(3), Some(2), Some(67))
    );
    assert_eq!(
        (pfj["blockerCount"].as_i64(), pfj["advisoryCount"].as_i64()),
        (Some(1), Some(1))
    );

    let rdir = tempfile::tempdir().unwrap();
    let report = rdir.path().join("report.json");
    let (code, out) = krate(&["migrate", "nextjs", r, "--report", report.to_str().unwrap()]);
    assert_eq!(code, 0, "{out}");
    let f: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    assert_eq!(f["preflight"]["routes"]["autoPercent"].as_i64(), Some(67));
    assert_eq!(f["preflight"]["blockers"].as_array().map(Vec::len), Some(1));
}

#[test]
fn migrate_verify_stops_before_writing_when_packages_are_missing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"dependencies":{"next":"16.0.0"}}"#,
    );
    write(
        root,
        "app/page.tsx",
        "export default function P() { return <main/>; }",
    );
    let (code, out) = krate(&[
        "migrate",
        "nextjs",
        root.to_str().unwrap(),
        "--apply",
        "--verify",
    ]);
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("@krate/core")
            && out.contains("Install the dependencies first")
            && out.contains("nothing was written"),
        "{out}"
    );
    assert!(!root.join("krate.config.ts").exists());
    assert!(root.join("app/page.tsx").exists());
    assert!(!root.join(".krate").exists());
}
