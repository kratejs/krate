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

#[test]
fn migrate_diff_autodetect_skip_libs_and_backup_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"dependencies":{"next":"15.0.0","framer-motion":"11.0.0"}}"#,
    );
    write(
        root,
        "app/page.tsx",
        "import Link from \"next/link\";\nimport { motion } from \"framer-motion\";\nexport default function Home() { return <motion.div><Link href=\"/\">Hi</Link></motion.div>; }\n",
    );
    let r = root.to_str().unwrap();

    // Auto-detect Next.js without specifying `nextjs`.
    let (code, out) = krate(&["migrate", r, "--offline"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Next.js migration plan:"), "{out}");

    // --diff prints unified hunks.
    let (code, diff) = krate(&["migrate", "nextjs", r, "--diff", "--offline"]);
    assert_eq!(code, 0, "{diff}");
    assert!(diff.contains("--- a/app/page.tsx"), "{diff}");
    assert!(diff.contains("+++ b/src/pages/index.tsx"), "{diff}");
    assert!(diff.contains("-import Link from \"next/link\";"), "{diff}");
    assert!(diff.contains("@krate/motion"), "{diff}");

    let patch = root.join("plan.patch");
    std::fs::write(&patch, &diff).unwrap();
    let check = Command::new("git")
        .current_dir(root)
        .args(["apply", "--check", "plan.patch"])
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    // --skip-libs leaves framer-motion untouched.
    let (code, diff_no_libs) =
        krate(&["migrate", "nextjs", r, "--diff", "--offline", "--skip-libs"]);
    assert_eq!(code, 0, "{diff_no_libs}");
    assert!(!diff_no_libs.contains("@krate/motion"), "{diff_no_libs}");

    // Apply with --backup-dir and verify backup listing + manifest routes.
    let (code, apply_out) = krate(&["migrate", "nextjs", r, "--apply", "--offline"]);
    assert_eq!(code, 0, "{apply_out}");
    assert!(root.join("src/pages/index.tsx").is_file());
    assert!(!root.join("app").exists());

    let (code, backups_json) = krate(&["migrate", "backups", r, "--json"]);
    assert_eq!(code, 0, "{backups_json}");
    let backups: serde_json::Value = serde_json::from_str(&backups_json).unwrap();
    let arr = backups.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["framework"].as_str(), Some("nextjs"));
    assert!(
        arr[0]["routes"].as_array().is_some_and(|rs| !rs.is_empty()),
        "manifest should record planned routes: {backups_json}"
    );

    // Roll back with --latest restores the original tree.
    let (code, rb_out) = krate(&["migrate", "rollback", "--latest", r]);
    assert_eq!(code, 0, "{rb_out}");
    assert!(root.join("app/page.tsx").is_file());
    assert!(!root.join("src/pages/index.tsx").exists());

    // After rollback, backups list is empty.
    let (code, backups_after) = krate(&["migrate", "backups", r, "--json"]);
    assert_eq!(code, 0, "{backups_after}");
    let arr_after: serde_json::Value = serde_json::from_str(&backups_after).unwrap();
    assert_eq!(arr_after.as_array().map(Vec::len), Some(0));
}

#[test]
fn migrate_manual_items_include_oxc_line_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"dependencies":{"next":"15.0.0"}}"#,
    );
    write(
        root,
        "pages/posts.tsx",
        "// comment\n\nexport async function getStaticProps() {\n  return { props: {} };\n}\nexport default function Posts() { return <main>Posts</main>; }\n",
    );
    let r = root.to_str().unwrap();
    let (code, out) = krate(&["migrate", "nextjs", r, "--offline"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("! pages/posts.tsx:3:"),
        "expected line number in manual follow-up:\n{out}"
    );
}

#[test]
fn verify_requires_a_manifest_and_local_probe_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    for flag in ["--browser-check", "--generate-content", "--serve-check"] {
        let (code, out) = krate(&["migrate", "verify", root, flag]);
        assert_ne!(code, 0);
        assert!(out.contains("No saved migration plan"), "{out}");
    }
    for path in ["https://example.org", "//example.org", "/a\nb", "/[slug]"] {
        let (code, out) = krate(&["migrate", "verify", root, "--probe", path]);
        assert_ne!(code, 0);
        assert!(out.contains("--probe"), "{out}");
    }
}

#[test]
fn migration_distinguishes_documentation_from_exports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"dependencies":{"next":"15","nextra":"2"}}"#,
    );
    write(
        root,
        "pages/index.mdx",
        "# Docs\n\n```js\nexport function getStaticProps() {}\n```",
    );
    write(root, "pages/_meta.json", r#"{"index":"Docs"}"#);
    write(
        root,
        "pages/demo.tsx",
        "// getStaticProps\nexport default function Page(){return <p/>}",
    );
    let (code, out) = krate(&[
        "migrate",
        "nextjs",
        root.to_str().unwrap(),
        "--offline",
        "--apply",
        "--json",
    ]);
    assert_eq!(code, 0, "{out}");
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        !report["plan"]["manual"]
            .to_string()
            .contains("getStaticProps"),
        "{out}"
    );
    assert!(
        std::fs::read_to_string(root.join("src/pages/index.mdx"))
            .unwrap()
            .starts_with("---\ntitle:")
    );
    assert!(
        std::fs::read_to_string(root.join("src/pages/_layout.tsx"))
            .unwrap()
            .contains("<nav")
    );
}

#[test]
fn migrate_comparison_only_accepts_local_origins_and_valid_thresholds() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_str().unwrap();
    for origin in [
        "https://example.com",
        "http://127.0.0.1:8000/path",
        "http://localhost:0",
        "http://localhost:8080@other",
    ] {
        let (code, out) = krate(&["migrate", "verify", root, "--compare-origin", origin]);
        assert_ne!(code, 0);
        assert!(out.contains("--compare-origin"), "{out}");
    }
    for value in ["-1", "101", "1"] {
        let (code, out) = krate(&["migrate", "verify", root, "--visual-threshold", value]);
        assert_ne!(code, 0);
        assert!(out.contains("--visual-threshold"), "{out}");
    }
    let (_, out) = krate(&[
        "migrate",
        "verify",
        root,
        "--compare-origin",
        "http://127.0.0.1:8080",
        "--visual-threshold",
        "0",
        "--responsive",
    ]);
    assert!(out.contains("No saved migration plan"), "{out}");
}

#[test]
fn vue_vite_inventory_is_read_only_and_separate_from_next() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.to_str().unwrap();
    let manifest = r#"{"name":"next","dependencies":{"vue":"3","pinia":"3"},"devDependencies":{"vite":"5","@vitejs/plugin-vue":"5"}}"#;
    write(root, "package.json", manifest);
    write(
        root,
        "vite.config.ts",
        "throw new Error('must not evaluate config')",
    );
    write(root, "src/views/App.vue", "<template>Home</template>");
    write(root, "src/App.scss", "body {}");
    write(root, "src/node_modules/vendor/Extra.vue", "");
    write(root, "dist/Other.vue", "");
    let (code, out) = krate(&["migrate", path, "--offline", "--json"]);
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["framework"], "vue-vite");
    assert_eq!(v["mode"], "inventory");
    assert_eq!(v["canApply"], false);
    assert_eq!(v["vueFiles"], 1);
    assert_eq!(v["sassFiles"], 1);
    assert_eq!(v["viteConfig"], "vite.config.ts");
    let (code, text) = krate(&["migrate", path]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("read-only") && text.contains("Pinia"),
        "{text}"
    );
    let report = root.join("report.json");
    let (code, _) = krate(&["migrate", path, "--report", report.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(!report.exists());
    assert!(
        v["manual"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item.as_str().unwrap().contains("Pinia"))
    );
    for flag in [
        "--apply",
        "--install",
        "--verify",
        "--diff",
        "--generate-content",
    ] {
        let (code, out) = krate(&["migrate", path, flag]);
        assert_ne!(code, 0, "{flag}");
        assert!(out.contains("read-only"), "{out}");
    }
    assert_eq!(
        std::fs::read_to_string(root.join("package.json")).unwrap(),
        manifest
    );
    assert!(!root.join(".krate").exists());
    assert!(!root.join("src/pages").exists());

    write(
        root,
        "package.json",
        r#"{"dependencies":{"vite":"5","vue":"3","next":"15"}}"#,
    );
    write(
        root,
        "pages/index.tsx",
        "export default function Page() { return <main/> }",
    );
    let (code, out) = krate(&["migrate", path, "--offline", "--json"]);
    assert_eq!(code, 0, "{out}");
    let next: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(next["framework"], "nextjs");
}
