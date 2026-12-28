//! Files Go's updater made: archives, patches and signatures of the three
//! kinds of installs. Written by its test fixture `newDeltaFix`.

use std::path::{Path, PathBuf};

use krate_native_update::archive::extract;
use krate_native_update::install::Place;
use krate_native_update::{Error, Feed, check};

use crate::common::{Fixture, files, now};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(source(name)).expect(name)
}

fn source(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/from_go");
    dir.join(name)
}

/// Version 1.0.0 of an install, as Go had it, and the feed of 1.1.0.
fn installed(kind: &str) -> Fixture {
    let mut f = Fixture::at("app", &[], |app| {
        std::fs::create_dir_all(app).expect("a directory");
        match kind {
            "file" => {
                let image = app.join("Acme.AppImage");
                std::fs::write(&image, data("file.old")).expect("written");
                let place = Place::of(&app.join("x"), Some(&image), "linux");
                (app.join("x"), place.expect("a file"))
            }
            "bundle" => {
                extract(&source("bundle-old.tar.gz"), app).expect("unpacked");
                #[cfg(unix)]
                {
                    let link = app.join("Acme.app/Contents/link");
                    std::os::unix::fs::symlink("app/app.json", link).expect("a link");
                }
                let program = app.join("Acme.app/Contents/acme");
                let place = Place::of(&program, None, "macos").expect("a bundle");
                (program, place)
            }
            _ => {
                extract(&source("tree-old.tar.gz"), app).expect("unpacked");
                let program = app.join("acme");
                let place = Place::of(&program, None, "linux").expect("a tree");
                (program, place)
            }
        }
    });
    #[derive(serde::Deserialize)]
    struct Made {
        public: String,
        feed: Feed,
    }
    let made: Made = serde_json::from_slice(&data(&format!("{kind}.json"))).expect("json");
    f.config.public_key = made.public;
    for url in [&made.feed.url, &made.feed.patches[0].url] {
        let name = url.trim_start_matches("/files/");
        f.server.put(&url.to_lowercase(), data(name));
    }
    f.feed = made.feed;
    f.tell();
    f
}

/// The files of version 1.1.0, from the whole archive.
fn wanted(kind: &str) -> Vec<(String, String)> {
    let dir = tempfile::tempdir().expect("temp dir");
    match kind {
        "file" => std::fs::copy(source("file.AppImage"), dir.path().join("Acme.AppImage"))
            .map(drop)
            .expect("copied"),
        "bundle" => extract(&source("bundle.zip"), dir.path()).expect("unpacked"),
        _ => extract(&source("tree.tar.gz"), dir.path()).expect("unpacked"),
    }
    files(dir.path())
}

fn app_files(f: &Fixture) -> Vec<(String, String)> {
    let kept = |name: &str| name.contains(".prev/") || name.ends_with(".prev");
    let mut all = f.installed();
    all.retain(|(name, _)| !kept(name) && !name.starts_with(".krate-prev/"));
    all
}

#[cfg_attr(windows, ignore = "the bundle has links")]
#[test]
fn patches_of_go_update_every_kind() {
    for kind in ["tree", "bundle", "file"] {
        let f = installed(kind);
        let mut update = check(&f.config, now()).expect("a feed").expect("newer");
        assert!(update.has_patch(), "{kind}");
        assert_eq!(update.download_size(), f.feed.patches[0].size);
        update.download(&mut |_, _| true).expect("downloaded");
        assert_eq!(update.patch_error, None, "{kind}");
        assert!(update.is_patched());
        let patch = format!("/files/{kind}.krpatch");
        assert_eq!(f.server.asked()[1..], [patch], "not the whole file");
        update.apply(now()).expect("installed");
        assert_eq!(app_files(&f), wanted(kind), "{kind}");
    }
}

#[cfg_attr(windows, ignore = "the bundle has links")]
#[test]
fn archives_of_go_update_every_kind() {
    for kind in ["tree", "bundle", "file"] {
        let mut f = installed(kind);
        f.feed.patches.clear();
        f.tell();
        let mut update = check(&f.config, now()).expect("a feed").expect("newer");
        update.download(&mut |_, _| true).expect("downloaded");
        assert!(!update.is_patched());
        update.apply(now()).expect("installed");
        assert_eq!(app_files(&f), wanted(kind), "{kind}");
    }
}

/// Whatever is wrong with a patch, the whole file is there.
#[test]
fn a_patch_that_does_not_fit_falls_back() {
    let update = |f: &Fixture| {
        let mut update = check(&f.config, now()).expect("a feed").expect("newer");
        update.download(&mut |_, _| true).expect("the whole file");
        assert!(!update.is_patched());
        update.apply(now()).expect("installed");
        assert_eq!(app_files(f), wanted("tree"));
        update.patch_error
    };
    // The user changed a file.
    let f = installed("tree");
    std::fs::write(f.app().join("acme"), "changed").expect("written");
    let e = update(&f).expect("an error").to_string();
    assert!(e.contains("not the one the patch was made for"), "{e}");
    // A signature for something else.
    let mut f = installed("tree");
    f.feed.patches[0].signature = f.feed.signature.clone();
    f.tell();
    assert_eq!(update(&f), Some(Error::BadSignature));
    // A patch from another version, one that is gone, and one that is larger.
    let mut f = installed("tree");
    f.feed.patches[0].from = "0.9.0".into();
    f.tell();
    assert_eq!(update(&f), None);
    let mut f = installed("tree");
    f.feed.patches[0].url = "/files/gone.krpatch".into();
    f.tell();
    update(&f).expect("an error");
    let mut f = installed("tree");
    f.feed.patches[0].size = f.feed.size;
    f.tell();
    assert_eq!(update(&f), None);
}

/// Manifests that try to leave the directory, signed or not.
#[test]
fn a_patch_does_not_leave_its_directory() {
    use krate_native_update::patch::{MAGIC, Manifest, build};
    let f = installed("tree");
    let good = data("tree.krpatch");
    let size = u32::from_be_bytes(good[8..12].try_into().expect("four bytes"));
    let (json, blobs) = good[12..].split_at(size as usize);
    let manifest: Manifest = serde_json::from_slice(json).expect("a manifest");
    let stage = f.app().join(".krate-new-x");
    let file = f.dir.path().join("x.krpatch");
    let try_it = |change: &dyn Fn(&mut Manifest)| {
        let mut manifest = manifest.clone();
        change(&mut manifest);
        let json = serde_json::to_vec(&manifest).expect("json");
        let size = u32::try_from(json.len()).expect("small").to_be_bytes();
        std::fs::write(&file, [&MAGIC[..], &size, &json, blobs].concat()).expect("written");
        let _ = std::fs::remove_dir_all(&stage);
        build(&file, &f.config.place, &stage, "1.0.0", "1.1.0")
    };
    try_it(&|_| ()).expect("as it was");
    for path in ["../evil", "/abs", "a/../../b", "a//b", "", "a\\b", "."] {
        try_it(&|m| m.entries[0].path = path.into()).expect_err(path);
    }
    for path in ["../evil", "/abs", "a//b", "a\\b"] {
        try_it(&|m| {
            let e = m.entries.iter_mut().find(|e| e.op == "diff");
            e.expect("a difference").from = path.into();
        })
        .expect_err(path);
    }
    try_it(&|m| {
        let twice = m.entries[0].clone();
        m.entries.push(twice);
    })
    .expect_err("twice the same");
    try_it(&|m| m.kind = "bundle".into()).expect_err("another kind");
    try_it(&|m| m.from = "0.9.0".into()).expect_err("another version");
    try_it(&|m| m.v = 2).expect_err("another format");
    try_it(&|m| m.entries.iter_mut().for_each(|e| e.offset = u64::MAX)).expect_err("no data");
    try_it(&|m| m.entries.iter_mut().for_each(|e| e.size = u64::MAX)).expect_err("too much");
    let link = |m: &mut Manifest, target: &str| {
        m.entries[0].kind = "l".into();
        m.entries[0].path = "link".into();
        m.entries[0].link = target.into();
    };
    try_it(&|m| link(m, "../..")).expect_err("a link that leaves");
    assert!(!f.dir.path().join("evil").exists());
}
