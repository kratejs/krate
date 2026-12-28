//! Packs the crates that the compiled page scripts of an app are built with, so
//! that `krate native build` works for any project, offline, with the runtime
//! of the same release as the compiler. The pack is part of the program.

use std::io::Write;
use std::path::{Path, PathBuf};

/// From this workspace.
const OURS: &[&str] = &["krate-js-rt", "krate-logic-abi"];
/// From crates.io, which cargo has downloaded for this very build.
const OTHERS: &[&str] = &[
    "regress",
    "memchr",
    "smallvec",
    "thin-vec",
    // The style engine has another version too.
    "num-bigint@0.4",
    "num-integer",
    "num-traits",
    "unicode-normalization",
    "tinyvec",
];

fn main() {
    let here = PathBuf::from(var("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(var("OUT_DIR"));
    let lock = here.join("../../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    let lock = read_text(&lock);
    let mut pack = Vec::new();
    for name in OURS {
        let dir = here.join("..").join(name);
        println!("cargo:rerun-if-changed={}", dir.join("src").display());
        add(&mut pack, name, &dir.join("src"), &format!("{name}/src"));
    }
    let registry = var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            var_os("HOME")
                .or_else(|| var_os("USERPROFILE"))
                .map(|h| Path::new(&h).join(".cargo"))
        })
        .expect("CARGO_HOME or a home directory")
        .join("registry/src");
    for name in OTHERS {
        let (name, of) = name.split_once('@').unwrap_or((name, ""));
        let version = version(&lock, name, of);
        let dir = std::fs::read_dir(&registry)
            .into_iter()
            .flatten()
            .flatten()
            .map(|index| index.path().join(format!("{name}-{version}")))
            .find(|dir| dir.join("src").is_dir())
            .unwrap_or_else(|| {
                panic!(
                    "no sources of {name} {version} below {}",
                    registry.display()
                )
            });
        add(
            &mut pack,
            name,
            &dir.join("src"),
            &format!("vendor/{name}/src"),
        );
        for entry in std::fs::read_dir(&dir).expect("the crate").flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if ["LICENSE", "COPYING", "UNLICENSE"]
                .iter()
                .any(|l| file.starts_with(l))
            {
                put(&mut pack, &format!("vendor/{name}/{file}"), &entry.path());
            }
        }
    }
    let file = std::fs::File::create(out.join("logic-runtime.gz")).expect("writable");
    let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::best());
    gz.write_all(&pack).expect("written");
    gz.finish().expect("written");
}

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"))
}

fn var_os(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

fn read_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The one version of a crate in the lock file that starts with `of`.
fn version(lock: &str, name: &str, of: &str) -> String {
    let line = format!("name = \"{name}\"");
    let mut lines = lock.lines();
    let mut found = Vec::new();
    while let Some(l) = lines.next() {
        if l == line
            && let Some(v) = lines.next().and_then(|v| v.strip_prefix("version = \""))
        {
            let v = v.trim_end_matches('"');
            if v.starts_with(of) {
                found.push(v.to_owned());
            }
        }
    }
    assert_eq!(
        found.len(),
        1,
        "one version of {name} in Cargo.lock: {found:?}"
    );
    found.remove(0)
}

/// Every file of a directory, under `as_` in the pack.
fn add(pack: &mut Vec<u8>, crate_name: &str, dir: &Path, as_: &str) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{crate_name}: {e}"));
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        // The host for tests, which no app has.
        if name == "doc_host.rs" {
            continue;
        }
        if path.is_dir() {
            add(pack, crate_name, &path, &format!("{as_}/{name}"));
        } else {
            put(pack, &format!("{as_}/{name}"), &path);
        }
    }
}

/// A name, a length and the content.
fn put(pack: &mut Vec<u8>, name: &str, file: &Path) {
    let data = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    pack.extend_from_slice(format!("{name}\n{}\n", data.len()).as_bytes());
    pack.extend_from_slice(&data);
}
