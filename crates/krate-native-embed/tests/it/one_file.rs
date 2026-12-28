use std::path::{Path, PathBuf};
use std::process::Command;

use krate_native_embed::resources::Resources;
use krate_native_embed::{Archive, Packer, exe, samples};

const ASKED: &str = "KRATE_EMBED_TEST_READS";
const NAMES: [&str; 3] = ["app.json", "dist/t\u{fc}r/[id]/index.html", "dist/big.png"];

fn content(name: &str) -> Vec<u8> {
    let n = if name.ends_with(".png") { 300_000 } else { 9 };
    name.bytes().cycle().take(name.len() * n).collect()
}

fn archive() -> Vec<u8> {
    let mut packer = Packer::default();
    for name in NAMES {
        packer.add(name, &content(name)).expect("added");
    }
    packer.finish().expect("an archive")
}

fn own() -> Vec<u8> {
    std::fs::read(std::env::current_exe().expect("a path")).expect("this program")
}

fn write(dir: &Path, name: &str, program: &[u8]) -> PathBuf {
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&path, program).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).expect("a program");
    }
    path
}

/// Not a test of its own: the copies of this program run it.
#[test]
fn a_copy_reads_its_app() {
    let Some(asked) = std::env::var_os(ASKED) else {
        return;
    };
    let app = Archive::own().transpose().expect("a whole archive");
    assert_eq!(app.is_some(), asked == "app");
    let Some(app) = app else { return };
    assert_eq!(app.names().count(), NAMES.len());
    for name in NAMES {
        assert_eq!(app.read(name).expect(name), content(name));
    }
    assert!(!app.has("dist") && app.read("gone").is_err() && app.open("gone").is_none());
}

fn run(program: &Path, asked: &str) {
    let mut command = Command::new(program);
    command.args(["--exact", "one_file::a_copy_reads_its_app"]);
    // Another test that starts a program may hold the new file for a moment.
    let out = (0..2400).find_map(|_| match command.env(ASKED, asked).output() {
        Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
            std::thread::sleep(std::time::Duration::from_millis(50));
            None
        }
        done => Some(done),
    });
    let out = out.expect("not busy").expect("it starts");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{asked}: {text}"
    );
}

#[test]
fn a_program_carries_an_app_and_runs() {
    let dir = tempfile::tempdir().expect("a directory");
    let mut program = own();
    let icon = b"\x89PNG\r\n\x1a\n not really".to_vec();
    let resources = Resources {
        app_id: "com.acme.app".into(),
        product: "Acme & S\u{f6}hne".into(),
        program: "Acme.exe".into(),
        version: "1.2.3-beta.1".into(),
        numbers: [1, 2, 3, 0],
        publisher: "Acme".into(),
        icons: vec![(256, icon.clone()), (16, icon)],
    };
    exe::dress(&mut program, &resources).expect("dressed");
    run(&write(dir.path(), "dressed", &program), "nothing");

    let archive = archive();
    exe::attach(&mut program, &archive, "com.acme.app").expect("attached");
    assert!(exe::attach(&mut program.clone(), &archive, "x").is_err());
    let path = write(dir.path(), "with an app", &program);
    run(&path, "app");
    let app = Archive::of_program(&path).expect("readable").expect("one");
    assert_eq!(app.read("app.json").expect("there"), content("app.json"));
    let machine = exe::machine(&path).expect("a program");
    let os = std::env::consts::OS.replace("macos", "darwin");
    assert_eq!(machine.os, os);

    #[cfg(target_os = "macos")]
    codesign(&path);
    #[cfg(windows)]
    explorer(&path);

    exe::detach(&mut program).expect("detached");
    exe::attach(&mut program, &archive, "com.acme.app").expect("attached again");
    run(&write(dir.path(), "again", &program), "app");
    exe::detach(&mut program).expect("detached");
    let path = write(dir.path(), "without", &program);
    assert!(Archive::of_program(&path).expect("readable").is_none());
    if cfg!(not(target_os = "macos")) {
        run(&path, "nothing");
    }
}

/// The tool of Apple accepts the file, and what it signs still has its app.
#[cfg(target_os = "macos")]
fn codesign(path: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("codesign").args(args).arg(path).output();
        let out = out.expect("codesign");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    if cfg!(target_arch = "aarch64") {
        run(&["--verify", "--strict", "--verbose=4"]);
    }
    run(&["--force", "--options", "runtime", "--sign", "-"]);
    run(&["--verify", "--strict", "--verbose=4"]);
    self::run(path, "app");
}

/// Windows reads the version out of the new resources.
#[cfg(windows)]
fn explorer(path: &Path) {
    let script = format!(
        "$v = (Get-Item -LiteralPath '{}').VersionInfo; \"$($v.ProductName)|$($v.ProductVersion)|$($v.FileVersion)|$($v.OriginalFilename)\"",
        path.display()
    );
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-Command"]);
    let script = format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; {script}");
    let out = command.arg(script).output().expect("powershell");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        text.trim().trim_start_matches('\u{feff}'),
        "Acme & S\u{f6}hne|1.2.3-beta.1|1.2.3.0|Acme.exe"
    );
}

#[test]
fn programs_of_other_systems_carry_an_app() {
    let dir = tempfile::tempdir().expect("a directory");
    let archive = archive();
    for os in ["linux", "windows", "darwin"] {
        for arch in ["amd64", "arm64"] {
            let name = format!("{os}-{arch}");
            let plain = samples::program(os, arch);
            let mut program = plain.clone();
            exe::dress(&mut program, &Resources::default()).expect("dressed");
            exe::attach(&mut program, &archive, "com.acme.app").expect("attached");
            let path = write(dir.path(), &name, &program);
            let machine = exe::machine(&path).expect("known");
            assert_eq!((machine.os, machine.arch), (os, arch));
            let app = Archive::of_program(&path).expect("readable").expect("one");
            for file in NAMES {
                assert_eq!(app.read(file).expect(file), content(file), "{name}");
            }
            if os == "darwin" {
                assert!(exe::is_signed(&program).expect("readable"));
            }
            exe::detach(&mut program).expect("detached");
            let path = write(dir.path(), "without", &program);
            assert!(Archive::of_program(&path).expect("readable").is_none());
        }
    }
    let both = [
        samples::program("darwin", "arm64"),
        samples::program("darwin", "amd64"),
    ];
    let both = both.map(|mut p| {
        exe::attach(&mut p, &archive, "com.acme.app").expect("attached");
        p
    });
    let joined = exe::join(&[&both[0], &both[1]]).expect("joined");
    let path = write(dir.path(), "both", &joined);
    assert_eq!(exe::machine(&path).expect("known").arch, "universal");
    let app = Archive::of_program(&path).expect("readable").expect("one");
    assert_eq!(app.read("app.json").expect("there"), content("app.json"));
    assert!(exe::join(&[&both[0], &both[0]]).is_err());
}

#[test]
fn the_same_files_give_the_same_archive() {
    assert_eq!(archive(), archive());
}

#[test]
fn what_is_no_shell_is_refused() {
    let refused = |mut data: Vec<u8>| exe::attach(&mut data, b"zip", "x").expect_err("refused");
    assert!(refused(b"#!/bin/sh\n".to_vec()).contains("neither"));
    let mut other = b"\x7fELF".to_vec();
    other.resize(4096, 0);
    assert!(refused(other).contains("no krate-shell"));
    // Cut off in every header.
    let whole = own();
    for n in [0, 3, 4, 20, 64, 200, 400] {
        let dir = tempfile::tempdir().expect("a directory");
        let path = write(dir.path(), "cut", &whole[..n]);
        let _ = exe::machine(&path);
        refused(whole[..n].to_vec());
    }
}
