//! The page scripts of an app as a library of the app.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

use krate_config::native::NativeConfig;
use krate_native::app::Target;
use krate_native::logic::{self, Scripts};
use krate_native_embed::Archive;

use crate::package::{app, made};

/// A built site with two pages, one of which needs the engine.
fn project(dir: &Path) {
    let dist = dir.join("app/dist");
    std::fs::create_dir_all(dist.join("assets")).expect("directories");
    for (name, text) in [
        (
            "index.html",
            r#"<script type="module" src="/assets/a-12345678.js"></script>"#,
        ),
        ("eval.html", r#"<script src="/assets/e.js"></script>"#),
        (
            "assets/a-12345678.js",
            "export const x = 1; document.title = 'a' + x;",
        ),
        ("assets/e.js", "window.x = new Function('return 1')()"),
    ] {
        std::fs::write(dist.join(name), text).expect("written");
    }
}

fn native(compile: &str) -> NativeConfig {
    let mut native = NativeConfig::default();
    native.scripts.compile = compile.into();
    native
}

fn build(
    dir: &Path,
    native: &NativeConfig,
    tools: Option<OsString>,
) -> Result<Vec<String>, String> {
    let target = Target::default();
    Scripts {
        root: dir,
        native,
        dist: dir.join("app/dist"),
        app: &dir.join("app"),
        target: &target,
        tools,
        verbose: false,
    }
    .build()
    .map_err(|errors| {
        errors
            .iter()
            .map(|d| format!("{} {}", d.message, d.hint))
            .collect()
    })
}

fn here() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("logic with space ")
        .tempdir()
        .expect("a directory");
    project(dir.path());
    dir
}

#[test]
fn without_being_asked_nothing_is_compiled() {
    let dir = here();
    assert_eq!(logic::DEFAULT, "never");
    for mode in ["", "never"] {
        assert_eq!(
            build(dir.path(), &native(mode), None),
            Ok(Vec::new()),
            "{mode:?}"
        );
    }
    assert!(!dir.path().join("app/logic.json").exists());
    assert!(!dir.path().join(".krate").exists());
}

#[test]
fn without_cargo_the_engine_runs_the_pages_and_the_build_says_so() {
    let dir = here();
    let nowhere = Some(OsString::from(dir.path().join("empty")));
    // Of an earlier build, which no longer fits.
    std::fs::write(dir.path().join("app/logic.json"), "{}").expect("written");
    let notes = build(dir.path(), &native("auto"), nowhere.clone()).expect("the build goes on");
    let said = notes.join("\n");
    assert!(
        said.contains("run on the script engine: cargo was not found"),
        "{said}"
    );
    assert!(said.contains("https://rustup.rs"), "{said}");
    assert!(!dir.path().join("app/logic.json").exists());

    let error = build(dir.path(), &native("always"), nowhere).expect_err("asked for");
    assert!(
        error.contains("cargo was not found") && error.contains("rustup"),
        "{error}"
    );
}

#[test]
fn the_packed_runtime_is_whole_and_needs_no_registry() {
    let dir = tempfile::tempdir().expect("a directory");
    let to = dir.path().join("runtime");
    logic::unpack(&to).expect("unpacked");
    for file in [
        "krate-js-rt/src/lib.rs",
        "krate-logic-abi/src/lib.rs",
        "vendor/regress/src/lib.rs",
        "vendor/memchr/src/lib.rs",
        "vendor/smallvec/src/lib.rs",
        "vendor/thin-vec/src/lib.rs",
        "vendor/num-bigint/src/lib.rs",
        "vendor/num-integer/src/lib.rs",
        "vendor/num-traits/src/lib.rs",
        "vendor/unicode-normalization/src/lib.rs",
        "vendor/tinyvec/src/lib.rs",
        "vendor/regress/LICENSE-MIT",
    ] {
        assert!(to.join(file).is_file(), "{file}");
    }
    // Every dependency of the crates of this workspace is in the pack.
    for name in ["krate-js-rt", "krate-logic-abi", "vendor/regress"] {
        let toml = std::fs::read_to_string(to.join(name).join("Cargo.toml")).expect("a manifest");
        let below = toml.split("[dependencies]").nth(1).unwrap_or("");
        for line in below.lines().filter(|l| !l.is_empty()) {
            assert!(line.contains("path = "), "{name}: {line}");
        }
    }
    let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    for (name, known) in [
        (
            "krate-js-rt",
            &[
                "regress",
                "smallvec",
                "thin-vec",
                "num-bigint",
                "unicode-normalization",
                "krate-logic-abi",
                "krate-doc",
                "blitz-dom",
                "url",
            ][..],
        ),
        ("krate-logic-abi", &[][..]),
    ] {
        let toml = std::fs::read_to_string(ws.join(name).join("Cargo.toml")).expect("a manifest");
        let below = toml.split("\n[dependencies]").nth(1).unwrap_or("");
        let below = below.split("\n[").next().unwrap_or("");
        for line in below
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let dep = line.split(['.', ' ', '=']).next().unwrap_or("");
            assert!(
                known.contains(&dep),
                "{name} got the dependency {dep}: add it to build.rs and MANIFESTS"
            );
        }
    }
    // A second time writes nothing, and what an older release left goes.
    let file = to.join("krate-js-rt/src/lib.rs");
    let before = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .expect("a time");
    std::fs::write(to.join("krate-js-rt/src/old.rs"), "").expect("written");
    logic::unpack(&to).expect("unpacked");
    assert_eq!(
        std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .expect("a time"),
        before
    );
    assert!(!to.join("krate-js-rt/src/old.rs").exists());
}

/// Builds the runtime from the pack with the cargo of this machine, as an app
/// outside of this repository does. Takes half a minute.
#[test]
#[ignore = "compiles the runtime; run with --ignored"]
fn the_library_of_an_app_is_built_and_built_again_only_after_a_change() {
    let dir = here();
    let name = match std::env::consts::OS {
        "windows" => "krate_app_logic.dll",
        "macos" => "libkrate_app_logic.dylib",
        _ => "libkrate_app_logic.so",
    };
    let notes = build(dir.path(), &native("always"), None).expect("built");
    assert!(
        notes
            .iter()
            .any(|n| n == "compiled scripts: 1 of 2 pages, 1 on the script engine"),
        "{notes:?}"
    );
    let app = dir.path().join("app");
    let library = std::fs::read(app.join("logic").join(name)).expect("the library");
    let entry = b"krate_logic_entry";
    assert!(library.windows(entry.len()).any(|w| w == entry));
    let list: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.join("logic.json")).expect("the list"))
            .expect("JSON");
    assert_eq!(list["version"], 1);
    assert_eq!(list["library"], name);
    assert_eq!(list["pages"]["index.html"], "compiled");
    assert!(
        list["pages"]["eval.html"]["engine"][0]
            .as_str()
            .is_some_and(|w| w.contains("new Function"))
    );

    let work = dir.path().join(".krate/native/logic");
    let outputs = || {
        // Cargo stores rlibs in deps or in build/<package>/<hash>/out.
        let mut dirs = Vec::new();
        for triple in work.join("target").read_dir().expect("a target").flatten() {
            let release = triple.path().join("release");
            dirs.push(release.join("deps"));
            for package in std::fs::read_dir(release.join("build")).into_iter().flatten().flatten() {
                for unit in std::fs::read_dir(package.path()).into_iter().flatten().flatten() {
                    dirs.push(unit.path().join("out"));
                }
            }
        }
        let mut all: Vec<_> = dirs
            .into_iter()
            .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
            .filter(|e| e.path().extension().is_some_and(|x| x == "rlib"))
            .map(|e| {
                (
                    e.file_name(),
                    e.metadata().and_then(|m| m.modified()).expect("a time"),
                )
            })
            .collect();
        all.sort();
        all
    };
    let first = outputs();
    assert!(
        first
            .iter()
            .any(|(n, _)| n.to_string_lossy().starts_with("libjs_a_12345678-")),
        "{first:?}"
    );
    build(dir.path(), &native("always"), None).expect("built");
    assert_eq!(outputs(), first, "nothing changed");

    // The bundler wrote the script again: a new name, and nothing of the old.
    let dist = app.join("dist");
    std::fs::rename(
        dist.join("assets/a-12345678.js"),
        dist.join("assets/a-87654321.js"),
    )
    .expect("renamed");
    std::fs::write(
        dist.join("index.html"),
        r#"<script type="module" src="/assets/a-87654321.js"></script>"#,
    )
    .expect("written");
    build(dir.path(), &native("always"), None).expect("built");
    let third = outputs();
    let has = |start: &str| {
        third
            .iter()
            .any(|(n, _)| n.to_string_lossy().starts_with(start))
    };
    assert!(
        has("libjs_a_87654321-") && !has("libjs_a_12345678-"),
        "{third:?}"
    );
    let runtime = |all: &[(std::ffi::OsString, std::time::SystemTime)]| {
        all.iter()
            .find(|(n, _)| n.to_string_lossy().starts_with("libkrate_js_rt-"))
            .cloned()
    };
    assert!(runtime(&first).is_some(), "the runtime was built");
    assert_eq!(runtime(&third), runtime(&first), "the runtime stays");
}

/// The names in the archive of a program of a package, and whether it has them.
fn packed(program: &[u8]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("program");
    std::fs::write(&path, program).expect("written");
    let archive = Archive::of_program(&path)
        .expect("readable")
        .expect("an app");
    archive.names().map(str::to_owned).collect()
}

fn zipped(path: &Path) -> Vec<(String, Vec<u8>)> {
    let file = std::fs::File::open(path).expect("there");
    let mut zip = zip::ZipArchive::new(file).expect("a zip");
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).expect("an entry");
            let mut data = Vec::new();
            entry.read_to_end(&mut data).expect("read");
            (entry.name().expect("a name").into_owned(), data)
        })
        .collect()
}

#[test]
fn an_installed_app_has_the_library_beside_its_program() {
    let mut app = app();
    app.logic = vec!["amd64", "arm64"];
    app.built("windows", "amd64");
    let done = app.package("windows", "amd64", &["zip"]);
    let files = zipped(&made(&done, "zip"));
    let names: Vec<&str> = files.iter().map(|f| &*f.0).collect();
    assert!(
        names
            .iter()
            .any(|n| n.ends_with("/logic/krate_app_logic.dll")),
        "{names:?}"
    );
    let program = files
        .iter()
        .find(|f| f.0.ends_with("Acme & Notes.exe"))
        .expect("the program");
    let inside = packed(&program.1);
    assert!(inside.iter().any(|n| n == "logic.json"), "{inside:?}");
    assert!(
        !inside.iter().any(|n| n.starts_with("logic/")),
        "{inside:?}"
    );
}

#[test]
fn a_universal_app_has_the_library_for_both_processors_or_none() {
    for (built, has) in [(&["amd64", "arm64"][..], true), (&["arm64"][..], false)] {
        let mut app = app();
        app.logic = built.to_vec();
        app.built("darwin", "arm64");
        app.built("darwin", "amd64");
        let done = app.package("darwin", "universal", &["zip"]);
        let files = zipped(&made(&done, "zip"));
        let library = files.iter().find(|f| {
            f.0.ends_with("Contents/Resources/logic/libkrate_app_logic.dylib")
        });
        assert_eq!(library.is_some(), has, "{built:?}");
        if let Some((_, data)) = library {
            assert!(
                data.starts_with(&[0xca, 0xfe, 0xba, 0xbe]),
                "both processors"
            );
        }
    }
}

#[test]
fn without_an_identity_macos_has_to_be_told_to_load_the_library() {
    let inside = [PathBuf::from(
        "Acme.app/Contents/Resources/logic/libkrate_app_logic.dylib",
    )];
    assert_eq!(
        logic::entitlement_without_identity(&inside),
        Some("com.apple.security.cs.disable-library-validation")
    );
    let other = [PathBuf::from(
        "Acme.app/Contents/Resources/host/krate-gohost",
    )];
    assert_eq!(logic::entitlement_without_identity(&other), None);
}

/// Rust that does not compile costs one script its compiled code, not the app
/// its build. A cargo in front of the real one spoils the Rust of one script.
#[cfg(unix)]
#[test]
#[ignore = "compiles the runtime; run with --ignored"]
fn a_script_whose_rust_does_not_compile_stays_on_the_engine() {
    use std::os::unix::fs::PermissionsExt;

    let dir = here();
    let dist = dir.path().join("app/dist");
    std::fs::write(
        dist.join("broken.html"),
        r#"<script type="module" src="/assets/b-12345678.js"></script>"#,
    )
    .expect("written");
    std::fs::write(
        dist.join("assets/b-12345678.js"),
        "const n = 1;\ndocument.title = n + 424242.5;",
    )
    .expect("written");
    let tools = dir.path().join("tools");
    std::fs::create_dir_all(&tools).expect("a directory");
    let wrapper = format!(
        "#!/bin/sh\nfor f in js_*/lib.rs; do\n  [ -f \"$f\" ] || continue\n  \
         sed 's/424242\\.5f64/(424242.5f64 + \"\")/' \"$f\" > \"$f.new\"\n  \
         mv \"$f.new\" \"$f\"\ndone\nexec '{}' \"$@\"\n",
        env!("CARGO")
    );
    let cargo = tools.join("cargo");
    std::fs::write(&cargo, wrapper).expect("written");
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).expect("set");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(&path)))
            .expect("a path");

    let error = build(dir.path(), &native("always"), Some(path.clone())).expect_err("an error");
    assert!(
        error.contains("assets/b-12345678.js line 2 column 1, `document.title = n + 424242.5;`")
            && error.contains("does not compile as Rust (error[E0"),
        "{error}"
    );

    let notes = build(dir.path(), &native("auto"), Some(path)).expect("built");
    assert!(
        notes.iter().any(|n| n.contains("line 2 column 1")
            && n.ends_with("so its pages run on the script engine")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n == "compiled scripts: 1 of 3 pages, 2 on the script engine"),
        "{notes:?}"
    );
}
