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
