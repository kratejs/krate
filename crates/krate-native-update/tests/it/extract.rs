use krate_native_update::archive::extract;

use crate::common::{Files, files, pairs, tar_gz, zip};

fn unpack(name: &str, archive: &[u8]) -> (tempfile::TempDir, Result<(), String>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join(name);
    std::fs::write(&file, archive).expect("written");
    let done = extract(&file, &dir.path().join("a/b/out")).map_err(|e| e.to_string());
    (dir, done)
}

#[test]
fn archives_unpack() {
    let all: Files = &[("acme", "new"), ("app/app.json", "{}")];
    for (name, archive) in [("u.tar.gz", tar_gz(all)), ("U.ZIP", zip(all))] {
        let (dir, done) = unpack(name, &archive);
        done.expect(name);
        assert_eq!(files(&dir.path().join("a/b/out")), pairs(all));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let program = dir.path().join("a/b/out/acme");
            let mode = std::fs::metadata(program).expect("a file").permissions();
            assert_eq!(mode.mode() & 0o777, 0o755);
        }
    }
    let (_dir, done) = unpack("u.rar", b"");
    done.expect_err("an unknown format");
    for name in ["u.zip", "u.tgz"] {
        let (_dir, done) = unpack(name, b"no archive");
        done.expect_err(name);
    }
}

#[test]
fn an_archive_does_not_leave_its_directory() {
    let bad: [Files; 9] = [
        &[("../evil", "x")],
        &[("a/../../evil", "x")],
        &[("..\\evil", "x")],
        &[("l -> /etc/passwd", "")],
        &[("a/l -> ../../x", "")],
        &[("l -> ..", "")],
        // Each of these links is harmless by itself.
        &[
            ("a/", ""),
            ("a/b -> ..", ""),
            ("c -> a/b/..", ""),
            ("c/evil", "x"),
        ],
        &[("a/", ""), ("l -> a", ""), ("l/evil", "x")],
        &[("a/", ""), ("a/f", "1"), ("l -> a/f", ""), ("l", "2")],
    ];
    for all in bad {
        let mut archives = vec![("u.tar.gz", tar_gz(all))];
        // The writer of zips has no directories here and no name twice.
        if !all.iter().any(|(n, _)| n.ends_with('/')) {
            archives.push(("u.zip", zip(all)));
        }
        for (name, archive) in archives {
            let (dir, done) = unpack(name, &archive);
            done.expect_err(&format!("{name} {all:?}"));
            let left = files(dir.path());
            let out = left.iter().find(|(n, _)| n.contains("evil"));
            assert_eq!(out, None, "{all:?}");
        }
    }
    // An absolute name is one below the directory.
    let (dir, done) = unpack("u.tar.gz", &tar_gz(&[("/etc/x", "1")]));
    done.expect("harmless");
    assert!(dir.path().join("a/b/out/etc/x").is_file());
}
