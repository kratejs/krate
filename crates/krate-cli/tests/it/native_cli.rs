//! `krate native` as a shell runs it.

use crate::commands_cli::Project;

const CONFIG: &str = "export default { native: { appId: \"com.example.app\" } };\n";

#[test]
fn check_tells_what_is_host_code_and_what_a_native_build_cannot_do() {
    let p = Project::new(&[
        ("krate.config.ts", CONFIG),
        (
            "src/lib/db.host.ts",
            "export function tasks() { return []; }\nexport const add = async () => {};\n",
        ),
        (
            "src/pages/index.tsx",
            "@host\nasync function now() { return 1; }\nexport default function Home() { return <p onClick={now}>x</p>; }\n",
        ),
        ("src/app.css", ".a { backdrop-filter: blur(2px) }\n"),
    ]);
    let (code, out) = p.krate(&["native", "check"]);
    assert_eq!(code, 0, "{out}");
    for line in [
        "host modules: 2",
        "  src/lib/db.host.ts (file name): tasks, add",
        "  src/pages/index.tsx (inline): now",
        "1 lean-page warning(s)",
        "+ Native check passed.",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    assert!(!out.contains("No `native` block"), "{out}");

    p.put(
        "src/api/tasks.ts",
        "export const GET = () => new Response();\n",
    );
    let (code, out) = p.krate(&["native", "check", "."]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("KR7175") && out.contains("x Native check failed: 1 error(s)."),
        "{out}"
    );
}

#[test]
fn other_commands() {
    let p = Project::new(&[]);
    std::fs::create_dir_all(p.root()).expect("the directory");
    let (code, out) = p.krate(&["native", "--help"]);
    assert!(code == 0 && out.starts_with("Usage: krate native"), "{out}");
    for (args, says) in [
        (&["native"][..], "Usage: krate native"),
        (&["native", "nonsense"], "Unknown native command: nonsense"),
        (&["native", "package"], "nothing to package for"),
        (&["native", "sign"], "KR7220"),
        (&["native", "rollout"], "needs --feed"),
        (&["native", "patch", "--patch-kind", "tree"], "--patch-exe"),
        (
            &["native", "package", "--rollout", "101"],
            "a percentage from 0 to 100",
        ),
        (&["native", "check", "--nonsense"], "nonsense"),
        (&["native", "plugin", "init"], "Go host code"),
        (&["native", "profile", "--idle", "soon"], "--idle needs"),
    ] {
        let (code, out) = p.krate(args);
        assert!(code != 0 && out.contains(says), "{args:?}: {out}");
    }
}

#[test]
fn starter_commands_use_one_directory_and_local_tools() {
    let p = Project::new(&[("keep", "")]);
    let (code, out) = p.krate(&["native", "init", "My", "App"]);
    assert!(code != 0 && !p.root().join("My").exists(), "{out}");
    let (code, out) = p.krate(&["native", "init", "Lukas's App"]);
    assert_eq!(code, 0, "{out}");
    let cd = if cfg!(windows) {
        "Set-Location -LiteralPath 'Lukas''s App'"
    } else {
        r"cd 'Lukas'\''s App'"
    };
    assert!(out.contains(cd) && out.contains("npm run build"), "{out}");
}

#[test]
fn bad_rollouts_fail_before_reading_a_feed() {
    let p = Project::new(&[("keep", "")]);
    for (args, hint) in [
        (&["--rollout", "25%%"][..], "percentage"),
        (&["--critical", "--uncritical"], "choose either"),
        (&["--halt", "--rollout", "50"], "cannot be combined"),
    ] {
        let mut cmd = vec!["native", "rollout", "--feed", "missing.json"];
        cmd.extend_from_slice(args);
        let (code, out) = p.krate(&cmd);
        assert!(code != 0 && out.contains(hint), "{out}");
    }
}

#[test]
fn distribution_errors_do_not_announce_success() {
    let p = Project::new(&[
        ("krate.config.ts", CONFIG),
        (
            "src/pages/index.tsx",
            "export default function Page() { return <main>Hello</main> }",
        ),
        ("shell", "fixture"),
    ]);
    let runtime = krate_diag::paths::canonicalize(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/runtime"),
    )
    .unwrap();
    if !runtime.join("dist/krate-features.json").is_file() {
        assert!(std::env::var_os("KRATE_REQUIRE_E2E").is_none());
        return;
    }
    std::fs::create_dir_all(p.root().join("node_modules/@krate")).unwrap();
    krate_diag::paths::link_dir(&runtime, p.root().join("node_modules/@krate/runtime")).unwrap();
    let target = krate_native::app::Target::default();
    p.put(
        &format!("dist-native/{}-{}", target.os, target.arch),
        "block the directory",
    );
    let (code, out) = p.krate(&["native", "build", "--shell", "shell"]);
    assert!(
        code != 0 && out.contains("assembling the distributable") && !out.contains("Done!"),
        "{out}"
    );
    p.put(
        "krate.config.ts",
        "export default {native: {appId: 'com.example.app', release: {compile: 'never'}}};",
    );
    std::fs::create_dir_all(p.root().join("other/report.json")).unwrap();
    let (code, out) = p.krate(&[
        "native",
        "build",
        "--release",
        "--out",
        "other",
        "--shell",
        "shell",
    ]);
    assert!(
        code != 0 && out.contains("writing the report") && !out.contains("Done!"),
        "{out}"
    );
}
