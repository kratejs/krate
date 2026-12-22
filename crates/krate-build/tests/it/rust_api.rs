//! Rust API routes with the machine's cargo: the crate routes are written
//! against passes its own tests, and a project's Cargo.toml works for Krate
//! and for cargo itself (rust-analyzer, `cargo check`).

use std::path::{Path, PathBuf};
use std::process::Command;

use krate_build::rustapi::{self, CompileError, Profile};

fn cargo_ready() -> bool {
    let Err(e) = rustapi::cargo_version(Path::new(".")) else {
        return true;
    };
    if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
        panic!("KRATE_REQUIRE_E2E=1: {e}");
    }
    eprintln!("skipped: {e}");
    false
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Runs cargo with its output in the project, whatever the tests' own is.
fn cargo(dir: &Path, args: &[&str]) {
    let target = std::env::var_os("KRATE_RUST_API_TARGET_DIR")
        .map_or_else(|| dir.join("target"), PathBuf::from);
    let out = Command::new("cargo")
        .args(args)
        .arg("--target-dir")
        .arg(target)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cargo {args:?}:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_handler_crate_passes_its_tests() {
    if !cargo_ready() {
        return;
    }
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/rustapi/krate");
    let t = tempfile::tempdir().unwrap();
    let manifest = std::fs::read_to_string(from.join("Cargo.toml.in")).unwrap();
    write(
        t.path(),
        "Cargo.toml",
        &format!(
            "{manifest}\n[dev-dependencies]\ntokio = {{ version = \"1\", features = [\"macros\"] }}\n[workspace]\n"
        ),
    );
    for e in std::fs::read_dir(from.join("src")).unwrap().flatten() {
        let name = e.file_name().into_string().unwrap();
        write(
            t.path(),
            &format!("src/{name}"),
            &std::fs::read_to_string(e.path()).unwrap(),
        );
    }
    cargo(t.path(), &["test", "--quiet"]);
}

#[test]
fn a_projects_cargo_toml_works_for_krate_and_cargo() {
    if !cargo_ready() {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let root = krate_diag::paths::canonicalize(t.path())
        .unwrap()
        .join("my app \u{e9}");
    write(
        &root,
        "Cargo.toml",
        &format!("{}greet = {{ path = \"libs/greet\" }}\n", rustapi::STARTER),
    );
    write(
        &root,
        "libs/greet/Cargo.toml",
        "[package]\nname = \"greet\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root,
        "libs/greet/src/lib.rs",
        "pub fn hi() -> &'static str { \"hi\" }\n",
    );
    write(&root, "src/api/_text.rs", "pub fn hi() -> &'static str { greet::hi() }\n");
    write(
        &root,
        "src/api/users/[id].rs",
        "pub async fn GET() -> &'static str { crate::_text::hi() }\n",
    );
    let plan = rustapi::plan(&root, &[]).unwrap().unwrap();
    let compile = || match rustapi::compile(&plan, Profile::Dev, None) {
        Ok(b) => b,
        Err(CompileError::Failed(d)) => panic!("{}", krate_diag::format_diagnostics(&d)),
        Err(CompileError::Cancelled) => panic!("cancelled"),
    };
    let built = compile();
    assert!(built.compiled && built.binary.is_file());
    for f in ["libs/greet/src/lib.rs", "src/api/users/[id].rs"] {
        let p = f.split('/').fold(root.clone(), |p, s| p.join(s));
        assert!(built.inputs.contains(&p), "{f} is not in {:?}", built.inputs);
    }
    let m = rustapi::load_manifest(&root, Profile::Dev).unwrap();
    assert_eq!(m.routes[0].pattern, "/api/users/[id]");
    assert!(!compile().compiled, "cargo compiled the same sources again");

    cargo(&root, &["check", "--quiet"]);
    assert!(root.join("Cargo.lock").is_file());
    // The lock file cargo wrote pins the host too.
    let again = compile();
    assert!(again.binary.is_file());

    // A compiler error is at the user's line.
    write(
        &root,
        "src/api/users/[id].rs",
        "pub async fn GET() -> std::time::Instant {\n    std::time::Instant::now()\n}\n",
    );
    let Err(CompileError::Failed(d)) = rustapi::compile(&plan, Profile::Dev, None) else {
        panic!("an Instant is not a response")
    };
    assert!(d[0].file.ends_with("[id].rs"), "{d:?}");
    assert_eq!(d[0].line, 1);
    assert!(d[0].message.contains("a handler cannot return"), "{d:?}");
}
