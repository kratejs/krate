use std::ops::Range;

use krate_native_proto::wire::Date;
use krate_native_update::install::Place;
use krate_native_update::{Error, Phase, Rollout, bucket, check};

use crate::common::{Files, Fixture, now, pairs, tar_gz, zip};

const OLD: Files = &[
    ("acme", "old program"),
    ("app/app.json", "old manifest"),
    ("app/stale.txt", "of the old version"),
    ("keep.txt", "of the user"),
];
const NEW: Files = &[("acme", "new program"), ("app/app.json", "new manifest")];

fn yes(_: u64, _: u64) -> bool {
    true
}

fn is_offered(f: &Fixture) -> bool {
    check(&f.config, now()).expect("an answer").is_some()
}

#[test]
fn an_update_replaces_the_files_and_keeps_the_old_ones() {
    let mut f = Fixture::new(OLD);
    f.publish("1.1.0", "acme-1.1.0.tar.gz", tar_gz(NEW));
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    assert_eq!((&*update.version, update.size), ("1.1.0", f.feed.size));
    assert_eq!(update.apply(now()), Err(Error::NotDownloaded));
    let mut last = (0, 0);
    update
        .download(&mut |done, total| {
            last = (done, total);
            true
        })
        .expect("downloaded");
    assert_eq!(last, (f.feed.size, f.feed.size));
    assert_eq!(f.installed(), pairs(OLD), "nothing is installed yet");
    f.server.asked();
    update.download(&mut yes).expect("there already");
    assert_eq!(f.server.asked(), [""; 0], "from the cache");
    update.apply(now()).expect("installed");
    let mut want = pairs(NEW);
    want.extend(pairs(&[
        (".krate-prev/acme", "old program"),
        (".krate-prev/app/app.json", "old manifest"),
        (".krate-prev/app/stale.txt", "of the old version"),
        ("keep.txt", "of the user"),
    ]));
    want.sort();
    assert_eq!(f.installed(), want);
    let state = f.config.state.load();
    let versions = (state.phase, &*state.from, &*state.to);
    assert_eq!(versions, (Phase::Pending, "1.0.0", "1.1.0"));
    assert_eq!(update.apply(now()), Err(Error::NotDownloaded), "once");
}

#[test]
fn only_newer_versions_count() {
    let mut f = Fixture::new(OLD);
    for (version, newer) in [
        ("1.0.0", false),
        ("1.0.0+7", false),
        ("0.9.9", false),
        ("1.0.0-rc.1", false),
        ("1.0.1-alpha", true),
        ("1.0.1", true),
    ] {
        f.publish(version, "a.tar.gz", tar_gz(NEW));
        assert_eq!(is_offered(&f), newer, "{version}");
    }
    // Not even when the value says so.
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.version = "0.9.0".into();
    let e = update.download(&mut yes).expect_err("a downgrade");
    assert!(e.to_string().contains("not newer"), "{e}");
}

#[test]
fn feeds_that_say_nothing_and_feeds_that_are_wrong() {
    let mut f = Fixture::new(OLD);
    assert!(!is_offered(&f), "not found");
    f.publish("1.1.0", "a.tar.gz", tar_gz(NEW));
    let refused = |f: &Fixture| check(&f.config, now()).err().expect("refused");
    f.config.insecure = false;
    assert!(refused(&f).to_string().contains("https"));
    f.config.insecure = true;
    f.feed.url = "file:///etc/passwd".into();
    f.tell();
    assert!(refused(&f).to_string().contains("https"));
    f.config.public_key = String::new();
    assert_eq!(refused(&f), Error::NotConfigured);
}

/// A genuine file of an older version, or of another system, under the name of
/// a newer version.
#[test]
fn a_file_with_another_signature_is_refused() {
    let mut f = Fixture::new(OLD);
    let file = tar_gz(NEW);
    f.publish("1.2.0", "a.tar.gz", file.clone());
    f.config.version = "1.1.0".into();
    let good = f.feed.signature.clone();
    let old = f.sign("1.0.1", &file);
    f.config.target = "windows-amd64".into();
    let json = serde_json::to_vec(&f.feed).expect("json");
    f.server.put("/feed/stable/windows-amd64", json);
    let refuse = |f: &Fixture| {
        let mut update = check(&f.config, now()).expect("a feed").expect("newer");
        assert_eq!(update.download(&mut yes), Err(Error::BadSignature));
        assert_eq!(update.apply(now()), Err(Error::NotDownloaded));
        let cache = f.config.cache.join("updates/1.2.0");
        let left = std::fs::read_dir(cache).expect("a directory").count();
        assert_eq!(left, 0, "nothing of it is kept");
        assert_eq!(f.installed(), pairs(OLD));
    };
    refuse(&f);
    f.config.target = "linux-amd64".into();
    f.feed.signature = old;
    f.tell();
    refuse(&f);
    // The right signature with other bytes of the same size.
    f.feed.signature = good;
    f.tell();
    let mut other = file.clone();
    other[file.len() / 2] ^= 1;
    f.server.put("/files/a.tar.gz", other);
    refuse(&f);
    // And one that is exchanged between the download and the install.
    f.server.put("/files/a.tar.gz", file.clone());
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.download(&mut yes).expect("good now");
    let cached = f.config.cache.join("updates/1.2.0/a.tar.gz");
    std::fs::write(cached, tar_gz(&[("acme", "evil")])).expect("written");
    update.apply(now()).expect_err("exchanged");
    assert_eq!(f.installed(), pairs(OLD));
    assert_eq!(f.config.state.load().phase, Phase::Idle);
}

#[test]
fn a_broken_download_leaves_the_app_and_goes_on_later() {
    let mut f = Fixture::new(OLD);
    let body = "x".repeat(300_000);
    let file = tar_gz(&[("acme", &body)]);
    // Compression makes it small, so it is cut early.
    let cut = file.len() / 2;
    f.publish("1.1.0", "a.tar.gz", file.clone());
    f.server.with(|s| s.cut = Some(0));
    check(&f.config, now())
        .err()
        .expect("a feed without its end");
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    f.server.with(|s| s.cut = Some(cut));
    update.download(&mut yes).expect_err("half a file");
    assert_eq!(update.apply(now()), Err(Error::NotDownloaded));
    assert_eq!(f.installed(), pairs(OLD));
    f.server.asked();
    let mut first = None;
    update
        .download(&mut |done, _| {
            first.get_or_insert(done);
            true
        })
        .expect("the rest");
    assert_eq!(first, Some(cut as u64), "it goes on where it was");
    assert_eq!(f.server.asked(), [format!("/files/a.tar.gz from {cut}")]);
    update.apply(now()).expect("installed");
    assert_eq!(f.installed()[1], ("acme".into(), body));

    // What is left of another file does not get in the way.
    let part = f.config.cache.join("updates/1.2.0/b.tar.gz.part");
    std::fs::create_dir_all(part.parent().expect("a parent")).expect("a directory");
    f.publish("1.2.0", "b.tar.gz", file.clone());
    f.feed.size = 0;
    f.tell();
    std::fs::write(&part, vec![7; file.len() + 9]).expect("written");
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.download(&mut yes).expect("from the start");
    let mut canceled = check(&f.config, now()).expect("a feed").expect("newer");
    std::fs::remove_dir_all(&f.config.cache).expect("no cache");
    assert_eq!(canceled.download(&mut |_, _| false), Err(Error::Canceled));
}

/// Archives that are signed and still wrong.
#[test]
fn an_update_that_cannot_be_installed_changes_nothing() {
    let mut f = Fixture::new(OLD);
    for (n, (name, file)) in [
        ("a.tar.gz", tar_gz(&[("other", "x")])),
        ("a.tar.gz", tar_gz(&[("acme", "x"), ("../evil", "x")])),
        ("a.tar.gz", tar_gz(&[("acme", "x"), (".krate-prev/a", "x")])),
        ("a.zip", b"no zip".to_vec()),
        ("a.AppImage", b"for another place".to_vec()),
    ]
    .into_iter()
    .enumerate()
    {
        f.publish(&format!("1.{}.0", n + 1), name, file);
        let mut update = check(&f.config, now()).expect("a feed").expect("newer");
        update.download(&mut yes).expect("signed");
        update.apply(now()).expect_err(name);
        assert_eq!(f.installed(), pairs(OLD), "{n}");
        assert_eq!(f.config.state.load().phase, Phase::Idle);
    }
}

#[test]
fn a_bundle_and_a_single_file() {
    let mut f = Fixture::at(
        "Acme.app",
        &[
            ("Contents/MacOS/acme", "old"),
            ("Contents/Resources/old.txt", "old"),
        ],
        |app| {
            let program = app.join("Contents/MacOS/acme");
            let place = Place::of(&program, None, "macos").expect("a bundle");
            (program, place)
        },
    );
    let new: Files = &[("Acme.app/Contents/MacOS/acme", "new")];
    let links: Files = &[
        new[0],
        ("Acme.app/Contents/Resources/link -> ../MacOS/acme", ""),
    ];
    let all = if cfg!(unix) { links } else { new };
    f.publish("1.1.0", "Acme.zip", zip(all));
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.download(&mut yes).expect("downloaded");
    update.apply(now()).expect("installed");
    let bundle = f.dir.path().join("Acme.app");
    let mut want = vec![("Contents/MacOS/acme".into(), "new".to_owned())];
    if cfg!(unix) {
        want.push(("Contents/Resources/link".into(), "-> ../MacOS/acme".into()));
    }
    assert_eq!(crate::common::files(&bundle), want);
    let mut beside: Vec<_> = std::fs::read_dir(f.dir.path())
        .expect("a directory")
        .map(|e| e.expect("an entry").file_name())
        .collect();
    beside.sort();
    assert_eq!(beside, [".Acme.app.prev", "Acme.app", "cache", "state"]);

    let mut f = Fixture::at("", &[("Acme.AppImage", "old")], |dir| {
        let image = dir.join("Acme.AppImage");
        let program = "/tmp/.mount_acme/acme";
        let place = Place::of(program.as_ref(), Some(&image), "linux").expect("a file");
        (program.into(), place)
    });
    f.publish("1.1.0", "Acme-1.1.0.AppImage", b"new".to_vec());
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.download(&mut yes).expect("downloaded");
    update.apply(now()).expect("installed");
    let read = |name: &str| std::fs::read(f.dir.path().join(name)).expect(name);
    assert_eq!(read("Acme.AppImage"), b"new");
    assert_eq!(read("Acme.AppImage.prev"), b"old");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let image = std::fs::metadata(f.dir.path().join("Acme.AppImage")).expect("a file");
        assert_eq!(
            image.permissions().mode() & 0o500,
            0o500,
            "it can be started"
        );
    }
}

#[test]
fn a_rollout_offers_the_update_to_a_part() {
    let mut f = Fixture::new(OLD);
    f.publish("1.1.0", "a.tar.gz", tar_gz(NEW));
    let place = bucket(&f.config.state.install_id(), "1.1.0");
    let mut offered = |percentage: f64, start: &str, critical, min_version: &str, now: &str| {
        f.feed.rollout = Some(Rollout {
            percentage,
            start: start.into(),
            ..Rollout::default()
        });
        f.feed.critical = critical;
        f.feed.min_version = min_version.into();
        f.tell();
        let now = Date::parse(now).expect("a time");
        let update = check(&f.config, now).expect("a feed");
        update.map(|u| (u.critical, u.required))
    };
    let (before, after) = ("2026-11-01T00:00:00Z", "2026-11-03T00:00:00Z");
    let day = "2026-11-02T00:00:00Z";
    let around: Range<f64> = place - 0.001..place + 0.001;
    assert_eq!(offered(around.start.max(0.0), "", false, "", after), None);
    assert_eq!(
        offered(around.end.min(100.0), "", false, "", after),
        Some((false, false))
    );
    assert_eq!(offered(0.0, "", false, "", after), None);
    assert_eq!(offered(0.0, "", true, "", after), Some((true, false)));
    assert_eq!(offered(0.0, "", false, "1.0.5", after), Some((false, true)));
    assert_eq!(offered(0.0, "", false, "0.9.0", after), None);
    assert_eq!(offered(100.0, day, false, "", before), None);
    assert_eq!(offered(100.0, day, false, "", after), Some((false, false)));
}

#[test]
fn the_user_chooses_a_channel() {
    let mut f = Fixture::new(OLD);
    f.publish("1.1.0", "a.tar.gz", tar_gz(NEW));
    f.config.channel = "beta".into();
    assert!(!is_offered(&f), "nothing is there");
    f.config.state.set_channel("stable").expect("kept");
    assert!(is_offered(&f));
}
