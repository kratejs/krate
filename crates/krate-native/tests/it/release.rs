//! Releases. The shell of these tests is this program, which links the place
//! for an app, so no real one has to be built.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use krate_build::Builder;
use krate_native::app::Target;
use krate_native::app::shell::Parts;
use krate_native::release::report::{FILE, Report};
use krate_native::release::{Release, Released};
use krate_native_embed::Archive;
use krate_native_proto::manifest::Manifest;

use crate::app::project;
use crate::common::Files;

fn shell() -> PathBuf {
    // Links the place for an app into this program.
    assert!(Archive::own().is_none());
    std::env::current_exe().expect("a path")
}

fn release(f: &Files, targets: &[&str]) -> Result<Released, Vec<krate_diag::Diagnostic>> {
    let targets = targets.iter().map(|t| Target::parse(t).expect("a target"));
    let release = Release {
        out: f.root().join("out"),
        targets: targets.collect(),
        verbose: false,
        shell: &|_: &Target, _: Parts| Ok(shell()),
    };
    release.build(Builder::for_project(f.root(), f.config.clone()))
}

fn archive(made: &Path) -> (Archive, Manifest) {
    let app = Archive::of_program(made)
        .expect("readable")
        .expect("an app");
    let json = app.read("app.json").expect("there");
    let manifest = serde_json::from_slice(&json).expect("a manifest");
    (app, manifest)
}

#[test]
fn one_file_for_each_target() {
    let Some(f) = project(|_| {}) else { return };
    let done = release(&f, &["linux/amd64", "darwin/arm64"]).expect("built");
    assert_eq!(done.made.len(), 2);
    let made = &done.made[0];
    assert!(made.program.starts_with(f.root().join("out/linux-amd64")));
    let (app, manifest) = archive(&made.program);
    assert!(app.has("dist/index.html") && app.has("dist/tasks/[id]/index.html"));
    let script = manifest.host_js.as_ref().expect("host code");
    assert!(app.has(&script.bundle) && app.has(&script.map));
    assert!(manifest.strict_permissions && manifest.permissions == ["dialog"]);
    let beside = std::fs::read_dir(made.program.parent().expect("a directory"));
    assert_eq!(beside.expect("read").count(), 1, "one file");

    let report = Report::read(&f.root().join("out")).expect("a report");
    assert_eq!((&*report.layout, report.host_js), ("executable", true));
    let dialog = &report.permissions[0];
    assert_eq!((&*dialog.name, &*dialog.sites[0].kind), ("dialog", "ui"));
    assert!(dialog.sites[0].file.ends_with("index.tsx"));
    assert_eq!(report.areas.shaken, ["db", "kv"], "no SQLite");
    let [first, second] = &*report.targets else {
        panic!("two targets")
    };
    assert_eq!(
        (&*first.target, &*second.target),
        ("linux/amd64", "darwin/arm64")
    );
    assert_eq!(first.size, made.size);
    let binary = f.root().join("out").join(&first.binary);
    assert_eq!(std::fs::metadata(binary).expect("there").len(), first.size);
    assert!(first.host.is_empty());
    assert!(std::fs::read_to_string(f.root().join("out").join(FILE)).is_ok());
}

#[test]
fn a_target_without_a_shell_is_an_error_with_a_hint() {
    let Some(f) = project(|_| {}) else { return };
    let release = Release {
        out: f.root().join("out"),
        targets: vec![Target::default()],
        verbose: false,
        shell: &|_: &Target, _: Parts| Err("there is none".into()),
    };
    let built = release.build(Builder::for_project(f.root(), f.config.clone()));
    let errors = built.err().expect("refused");
    assert_eq!(errors[0].code.as_str(), "KR7215");
    assert!(errors[0].message.contains("there is none") && errors[0].hint.contains("--shell"));
}

/// The host child in one program answers without the runtime or the bundle.
fn compiled(runtime: &str) {
    let f = project(|n| n.host.runtime = runtime.into());
    let Some(f) = f else { return };
    let here = Target::default();
    let target = format!("{}/{}", here.os, here.arch);
    let done = release(&f, &[&target]).unwrap_or_else(|e| panic!("{e:#?}"));
    let made = &done.made[0].program;
    let (app, manifest) = archive(made);
    assert!(manifest.host_js.is_none());
    let [child] = &*manifest.host_children else {
        panic!("one child: {manifest:#?}")
    };
    assert!(child.command.is_empty() && !app.names().any(|n| n.starts_with("host/")));
    let program = made.with_file_name("").join(&child.entry);
    let report = Report::read(&f.root().join("out")).expect("a report");
    let listed = &report.targets[0].host;
    assert_eq!(
        listed,
        &[format!("{}-{}/{}", here.os, here.arch, child.entry)]
    );

    let dir = tempfile::tempdir().expect("a directory");
    let alone = dir.path().join(program.file_name().expect("a name"));
    std::fs::copy(&program, &alone).expect("copied");
    let mut command = Command::new(&alone);
    let socket = if cfg!(windows) {
        format!(r"\\.\pipe\krate-test-{runtime}-{}", std::process::id()).into()
    } else {
        dir.path().join("s")
    };
    command.env("PATH", "").env("KRATE_GOHOST_SOCKET", socket);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = (0..2400).find_map(|_| match command.spawn() {
        // Another test that starts a program at this moment may hold the copy.
        Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
            std::thread::sleep(std::time::Duration::from_millis(50));
            None
        }
        started => Some(started.expect("it starts")),
    });
    let child = child.as_mut().expect("not busy");
    let mut line = String::new();
    let out = child.stdout.take().expect("piped");
    std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut line).expect("a line");
    let _ = child.kill();
    let _ = child.wait();
    assert!(line.starts_with("ready"), "{line:?}");
}

#[test]
fn a_node_host_becomes_a_program() {
    // Without the tool npx would download it.
    let there = |name: &str| Command::new(name).arg("--help").output().is_ok();
    let ci = std::env::var_os("KRATE_REQUIRE_E2E").is_some();
    if ci || there("postject") {
        compiled("node");
    }
}

#[test]
fn a_bun_host_becomes_a_program() {
    if Command::new("bun").arg("--version").output().is_ok() {
        compiled("bun");
    }
}

#[test]
fn a_release_does_not_leave_the_runtime_to_others() {
    let f = project(|n| {
        n.host.runtime = "node".into();
        n.host.bundle = Some(false);
    });
    let Some(f) = f else { return };
    let errors = release(&f, &["linux/amd64"]).err().expect("refused");
    assert_eq!(errors[0].code.as_str(), "KR7233");
}
