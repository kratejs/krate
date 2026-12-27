//! The whole way of an update: two releases are packaged with their feeds, and
//! the client that every app has inside installs the second over the first and
//! takes it back.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use krate_config::native::NativeUpdater;
use krate_native::package::sign::Keys;
use krate_native::package::update::{Edit, Kind, PatchOf, Release, Rollout, edit, write_patch};
use krate_native::package::{Package, Packaged};
use krate_native_proto::wire::Date;
use krate_native_update::boot::{Boot, BootConfig, boot};
use krate_native_update::install::Place;
use krate_native_update::{Config, Feed, Key, StateDir, archive, check};

use crate::package::{App, app, here, made};

/// Serves a directory and writes down what was asked for.
fn serve(dir: PathBuf) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let list = asked.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            lines.take_while(|l| !l.is_empty()).for_each(drop);
            let name = first.split(' ').nth(1).unwrap_or_default();
            let name = name.trim_start_matches('/').to_owned();
            let file = std::fs::read(dir.join(&name)).ok();
            list.lock().expect("lock").push(name);
            let status = if file.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let body = file.unwrap_or_default();
            let size = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(&body);
        }
    });
    (url, asked)
}

fn release(app: &App, key: &Key, base: &str, release: Release) -> Packaged {
    let (os, arch) = here();
    let package = Package {
        out: app.root.join("out"),
        os,
        arch,
        // The archive is what the updater takes; the rest is not about it.
        formats: vec![
            if cfg!(target_os = "linux") {
                "tar.gz"
            } else {
                "zip"
            }
            .into(),
        ],
        base_url: base.into(),
        tools: Some(Default::default()),
        keys: Keys {
            vars: [("KRATE_UPDATER_PRIVATE_KEY".to_owned(), key.private())].into(),
            ..Keys::default()
        },
        release,
        ..Package::default()
    };
    let done = package.run(&app.root, &app.native);
    done.unwrap_or_else(|e| panic!("{e:#?}"))
}

fn files(at: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, at: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(at).expect("a directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let name = path.strip_prefix(root).expect("inside");
                out.insert(
                    name.to_string_lossy().replace('\\', "/"),
                    std::fs::read(&path).expect("read"),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(at, at, &mut out);
    out
}

/// The directory of the app in an unpacked archive, and its program.
fn unpacked(dir: &Path) -> (PathBuf, PathBuf) {
    if cfg!(target_os = "macos") {
        let app = dir.join("Acme & Notes.app");
        return (app.clone(), app.join("Contents/MacOS/Acme & Notes"));
    }
    if cfg!(windows) {
        let app = dir.join("Acme & Notes");
        return (app.clone(), app.join("Acme & Notes.exe"));
    }
    (dir.to_owned(), dir.join("acme-notes"))
}

#[test]
fn a_release_replaces_the_one_before_and_goes_back() {
    let mut app = app();
    let (os, arch) = here();
    let key = Key::generate().expect("a key");
    app.native.updater = Some(NativeUpdater {
        url: "https://acme.example/latest-{target}.json".into(),
        public_key: key.public(),
        ..NativeUpdater::default()
    });
    let hosted = app.root.join("hosted");
    std::fs::create_dir_all(&hosted).expect("a directory");
    let (url, asked) = serve(hosted.clone());

    let mut n = 1u32;
    let numbers = std::iter::repeat_with(|| {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (n >> 16) as u8
    });
    app.data = numbers.take(100_000).collect();
    app.version("1.0.0");
    app.built(&os, &arch);
    let first = release(&app, &key, &url, Release::default());
    let first = first
        .artifacts
        .iter()
        .find(|a| a.update)
        .expect("an archive");
    let old = app
        .root
        .join("old")
        .join(first.path.file_name().expect("a name"));
    std::fs::create_dir_all(old.parent().expect("a parent")).expect("a directory");
    std::fs::rename(&first.path, &old).expect("moved");
    let installed = app.root.join("installed");
    archive::extract(&old, &installed).expect("installed");
    let (place, program) = unpacked(&installed);
    let before = files(&place);

    app.version("1.1.0");
    app.data[5000..5100].fill(0);
    app.built(&os, &arch);
    let second = release(
        &app,
        &key,
        &url,
        Release {
            from: vec!["old".into()],
            notes: "Better.".into(),
            ..Release::default()
        },
    );
    for a in &second.artifacts {
        if a.path.is_file() {
            let to = hosted.join(a.path.file_name().expect("a name"));
            std::fs::copy(&a.path, to).expect("hosted");
        }
    }
    let feed = hosted.join(format!("latest-{os}-{arch}.json"));
    let read = |p: &Path| Feed::parse(&std::fs::read(p).expect("there")).expect("a feed");
    let (whole, patch) = (read(&feed).size, read(&feed).patches[0].clone());
    assert_eq!(patch.from, "1.0.0");
    assert!(patch.size * 2 < whole, "{} of {whole}", patch.size);

    let state = StateDir::new(app.root.join("state"));
    let config = |version: &str| Config {
        url: format!("{url}/latest-{{target}}.json"),
        public_key: key.public(),
        app_id: "com.acme.notes".into(),
        version: version.into(),
        target: format!("{os}-{arch}"),
        channel: String::new(),
        state: state.clone(),
        cache: app.root.join("cache"),
        program: program.clone(),
        place: Place::of(&program, None, std::env::consts::OS).expect("a place"),
        agent: ureq::Agent::new_with_defaults(),
        insecure: true,
        log: Arc::new(|l| println!("{l}")),
    };
    // Nobody is offered a release that was stopped, and all when it goes on.
    let part = |percentage| Edit {
        rollout: Some(Rollout {
            percentage,
            ..Rollout::default()
        }),
        ..Edit::default()
    };
    edit(&feed, &part(0.0)).expect("edited");
    let none = check(&config("1.0.0"), Date::now()).expect("a feed");
    assert!(none.is_none());
    edit(&feed, &part(100.0)).expect("edited");
    let update = check(&config("1.0.0"), Date::now()).expect("a feed");
    let mut update = update.expect("a newer version");
    assert_eq!((&*update.version, &*update.notes), ("1.1.0", "Better."));

    asked.lock().expect("lock").clear();
    update.download(&mut |_, _| true).expect("downloaded");
    assert!(update.is_patched(), "{:?}", update.patch_error);
    let got = asked.lock().expect("lock").clone();
    assert!(
        matches!(&*got, [one] if one.ends_with(".krpatch")),
        "{got:?}"
    );
    update.apply(Date::now()).expect("installed");
    let fresh = app.root.join("fresh");
    let archive = second.artifacts.iter().find(|a| a.update).expect("one");
    archive::extract(&archive.path, &fresh).expect("unpacked");
    let mut now = files(&place);
    now.retain(|name, _| !name.starts_with(".krate-"));
    assert!(now == files(&unpacked(&fresh).0), "as a new installation");
    assert!(now != before);

    // The first start of the new version ends too soon, and the second undoes it.
    let place_of = config("1.1.0").place;
    let start = || {
        let config = BootConfig {
            state: &state,
            version: "1.1.0",
            place: &place_of,
            starts: 1,
            within: Duration::from_secs(3600),
            log: &|l| println!("{l}"),
        };
        boot(&config, Date::now()).expect("a start")
    };
    let Boot::Watched(guard) = start() else {
        panic!("a new version is watched");
    };
    drop(guard);
    let second = start();
    assert!(
        matches!(second, Boot::RolledBack(_)),
        "second start: {second:?}, state: {:?}",
        state.load()
    );
    let mut now = files(&place);
    now.retain(|name, _| !name.starts_with(".krate-"));
    assert!(now == before, "the files of 1.0.0 are back");
}

#[test]
fn a_patch_by_hand_and_a_feed_that_is_changed() {
    let dir = tempfile::tempdir().expect("a directory");
    let at = |name: &str| dir.path().join(name);
    let body: Vec<u8> = (0..60_000u32).map(|i| (i * i >> 7) as u8).collect();
    std::fs::write(at("a.AppImage"), &body).expect("written");
    std::fs::write(at("b.AppImage"), [&body[..], b"more"].concat()).expect("written");
    let key = Key::generate().expect("a key");
    let of = PatchOf {
        app_id: "com.acme.notes",
        target: "linux-amd64-appimage",
        from: "1.0.0",
        to: "1.1.0",
    };
    let (a, b) = (at("a.AppImage"), at("b.AppImage"));
    let made = write_patch(&a, &b, Kind::File, &of, &key, &at("p.krpatch"), "");
    let made = made.expect("a patch");
    assert_eq!((&*made.url, made.from), ("p.krpatch", "1.0.0".to_owned()));
    assert!(made.size < 1000, "{}", made.size);

    let feed = at("feed.json");
    let signature = &made.signature;
    let text = format!(
        r#"{{"version":"1.1.0","url":"b","signature":"{signature}","critical":true,"other":1}}"#
    );
    std::fs::write(&feed, text).expect("written");
    let change = Edit {
        critical: Some(false),
        min_version: Some("1.0.5".into()),
        ..Edit::default()
    };
    edit(&feed, &change).expect("changed");
    let text = std::fs::read_to_string(&feed).expect("there");
    assert!(
        text.contains("\"other\": 1") && !text.contains("critical"),
        "{text}"
    );
    assert!(text.contains("\"min_version\": \"1.0.5\""), "{text}");
    let change = Edit {
        min_version: Some("soon".into()),
        ..Edit::default()
    };
    assert_eq!(
        edit(&feed, &change).expect_err("no version")[0]
            .code
            .as_str(),
        "KR7227"
    );
    assert_eq!(std::fs::read_to_string(&feed).expect("there"), text);
}

#[test]
fn a_key_has_to_fit_the_app() {
    let mut app = app();
    let (os, arch) = here();
    app.built(&os, &arch);
    let other = Key::generate().expect("a key").public();
    app.native.updater = Some(NativeUpdater {
        public_key: other,
        ..NativeUpdater::default()
    });
    let done = app.package(&os, &arch, &[]);
    assert!(
        done.notes
            .iter()
            .any(|n| n.contains("KRATE_UPDATER_PRIVATE_KEY"))
    );
    assert!(!done.artifacts.iter().any(|a| a.format == "update-feed"));
    let key = Key::generate().expect("a key").private();
    let package = Package {
        out: app.root.join("out"),
        os,
        arch,
        tools: Some(Default::default()),
        keys: Keys {
            vars: [("KRATE_UPDATER_PRIVATE_KEY".to_owned(), key)].into(),
            ..Keys::default()
        },
        ..Package::default()
    };
    let e = package
        .run(&app.root, &app.native)
        .expect_err("another key");
    assert_eq!(e[0].code.as_str(), "KR7227");
    made(
        &done,
        if cfg!(target_os = "linux") {
            "tar.gz"
        } else {
            "zip"
        },
    );
}
