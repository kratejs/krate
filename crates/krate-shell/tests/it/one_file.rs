//! The app inside the program, as a release has it.

use std::path::{Path, PathBuf};
use std::process::Command;

use krate_native_embed::{Packer, exe, sha256};

use super::binary::{Shell, get, unless_busy};

/// Puts files into a copy of the shell.
fn program(dir: &Path, files: &[(&str, &[u8])]) -> PathBuf {
    let mut packer = Packer::default();
    for (name, data) in files {
        packer.add(name, data).expect("packed");
    }
    let mut data = std::fs::read(env!("CARGO_BIN_EXE_krate-shell")).expect("the shell");
    let archive = packer.finish().expect("an archive");
    exe::attach(&mut data, &archive, "dev.krate.one").expect("attached");
    let path = dir.join(format!("My \u{e9} App{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&path, data).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).expect("a program");
    }
    path
}

/// The directories of the user, apart from the real ones.
fn at_home<'c>(command: &'c mut Command, home: &Path) -> &'c mut Command {
    for name in [
        "HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        command.env(name, home);
    }
    command
}

const PAGE: &[u8] =
    b"<!doctype html><html><head><title>one</title></head><body><p id=x>hi</p></body></html>";

#[test]
fn a_program_runs_the_app_inside_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let manifest = br#"{"appId":"dev.krate.one","productName":"One","version":"1.2.3","assets":"dist",
        "hostjs":{"bundle":"host/host.js"},"fallbacks":[{"pattern":"/t/[id]","file":"t/[id]/index.html"}]}"#;
    let big = vec![b'x'; 3 << 20];
    let shell = program(
        dir.path(),
        &[
            ("app.json", manifest),
            ("dist/index.html", PAGE),
            ("dist/t/[id]/index.html", PAGE),
            ("dist/big.txt", &big),
            (
                "host/host.js",
                b"console.log('host booted', process.env.NODE_ENV)",
            ),
        ],
    );
    let out = unless_busy(|| Command::new(&shell).arg("--version").output()).stdout;
    assert_eq!(String::from_utf8_lossy(&out).trim(), "One 1.2.3");
    let out = Command::new(&shell).args(["--browser", "--dev"]).output();
    let out = out.expect("it starts");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("--dev is not available"), "{said}");

    let home = dir.path().join("home");
    // Another app in the arguments is not run in its name.
    let other = super::binary::app(r#"{"appId":"dev.krate.other"}"#);
    let mut command = Command::new(&shell);
    at_home(&mut command, &home)
        .arg("--browser")
        .arg(other.path());
    let running = Shell::spawn(&mut command);
    let url = running.line();
    let url = url.strip_prefix("url ").expect("the url").to_owned();
    assert_eq!(running.line(), "ready");
    running.logs("[host] host booted production");
    let (base, _) = url.split_once('?').expect("a token");
    let first = get(&url, "");
    let cookie = first.lines().find_map(|l| l.strip_prefix("set-cookie: "));
    let cookie = cookie.and_then(|c| c.split(';').next()).expect("a cookie");
    let cookie = format!("Cookie: {cookie}\r\n");
    let page = |path: &str| get(&format!("{base}{path}"), &cookie);
    assert!(page("").contains("<title>one</title>"));
    assert!(page("t/7").starts_with("HTTP/1.1 200"));
    assert!(page("big.txt").len() > big.len());
    assert!(page("gone").starts_with("HTTP/1.1 404"));
    assert!(page("app.json").starts_with("HTTP/1.1 404"));
}

/// The host here is no program, so the shell ends when it starts it. By then it
/// has unpacked it.
#[test]
fn the_go_host_is_unpacked_and_checked() {
    let dir = tempfile::tempdir().expect("a directory");
    let home = dir.path().join("home");
    let host = b"not a program".to_vec();
    let name = format!("gohost/krate-gohost{}", std::env::consts::EXE_SUFFIX);
    let start = |hash: &str| {
        let manifest = format!(
            r#"{{"appId":"dev.krate.one","assets":"dist","gohost":{{"binary":"{name}","sha256":"{hash}"}}}}"#
        );
        let files: [(&str, &[u8]); 3] = [
            ("app.json", manifest.as_bytes()),
            ("dist/index.html", PAGE),
            (&name, &host),
        ];
        let shell = program(dir.path(), &files);
        let mut command = Command::new(shell);
        let command = at_home(&mut command, &home).arg("--browser");
        let out = unless_busy(|| command.output());
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let said = start(&"0".repeat(64));
    assert!(said.contains("is damaged"), "{said}");
    let hash = sha256(&host);
    let found = || {
        let all = walk(&home);
        all.into_iter()
            .find(|p| p.to_string_lossy().contains("krate-gohost"))
    };
    assert_eq!(found(), None);
    start(&hash);
    let path = found().expect("unpacked");
    assert_eq!(std::fs::read(&path).expect("there"), host);
    assert!(path.to_string_lossy().contains(&hash[..16]));
    // What somebody changed is written again.
    std::fs::write(&path, b"other").expect("written");
    start(&hash);
    assert_eq!(std::fs::read(&path).expect("there"), host);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .flat_map(|e| {
            let path = e.path();
            if path.is_dir() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}
