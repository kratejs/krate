use std::time::{Duration, Instant};

use krate_native_update::boot::{Boot, BootConfig, boot, clean_up};
use krate_native_update::install::Place;
use krate_native_update::{Phase, StateDir, check};

use crate::common::{Files, Fixture, files, now, pairs, tar_gz};

const OLD: Files = &[("acme", "old"), ("app/app.json", "old")];
const NEW: Files = &[("acme", "new"), ("app/new.txt", "new"), ("extra", "new")];
const LONG: Duration = Duration::from_secs(3600);

/// An app that was just updated to 1.1.0.
fn updated() -> Fixture {
    let mut f = Fixture::new(OLD);
    f.publish("1.1.0", "a.tar.gz", tar_gz(NEW));
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.download(&mut |_, _| true).expect("downloaded");
    update.apply(now()).expect("installed");
    f
}

fn starts(state: &StateDir, place: &Place, version: &str, starts: u32, within: Duration) -> Boot {
    let config = BootConfig {
        state,
        version,
        place,
        starts,
        within,
        log: &|line| println!("{line}"),
    };
    boot(&config, now()).expect("a start")
}

fn start(f: &Fixture, version: &str) -> Boot {
    starts(&f.config.state, &f.config.place, version, 1, LONG)
}

#[test]
fn a_version_that_starts_stays() {
    let f = updated();
    let Boot::Watched(guard) = start(&f, "1.1.0") else {
        panic!("the first start is watched")
    };
    assert_eq!(f.config.state.load().starts, 1);
    guard.confirm().expect("kept");
    guard.confirm().expect("twice does no harm");
    assert_eq!(f.installed(), pairs(NEW), "the old files are gone");
    drop(guard);
    assert!(matches!(start(&f, "1.1.0"), Boot::Normal));
    assert_eq!(f.config.state.load().phase, Phase::Idle);
}

#[test]
fn a_version_that_does_not_is_undone() {
    let f = updated();
    // The process ends, and its lock with it.
    drop(start(&f, "1.1.0"));
    let Boot::RolledBack(event) = start(&f, "1.1.0") else {
        panic!("the version before comes back")
    };
    assert_eq!((&*event.failed, &*event.restored), ("1.1.0", "1.0.0"));
    assert!(
        event.reason.contains("without confirming"),
        "{}",
        event.reason
    );
    assert_eq!(f.installed(), pairs(OLD), "with nothing of the new one");
    let state = f.config.state.load();
    assert_eq!(
        (state.phase, &state.event),
        (Phase::RolledBack, &Some(event))
    );
    assert!(matches!(start(&f, "1.0.0"), Boot::Normal));
    assert!(
        check(&f.config, now()).expect("a feed").is_none(),
        "not again"
    );
    f.config.state.acknowledge().expect("kept");
    let state = f.config.state.load();
    assert_eq!((state.phase, state.event), (Phase::Idle, None));
    assert_eq!(state.failed, ["1.1.0"]);
}

/// Go takes the second copy for a crash of the first.
#[test]
fn a_second_copy_does_not_undo_the_first() {
    let f = updated();
    let first = start(&f, "1.1.0");
    assert!(matches!(first, Boot::Watched(_)));
    assert!(matches!(start(&f, "1.1.0"), Boot::Busy));
    assert_eq!(f.config.state.load().starts, 1);
    drop(first);
    assert!(matches!(start(&f, "1.1.0"), Boot::RolledBack(_)));
}

#[test]
fn a_start_that_hangs_counts_as_failed() {
    let f = updated();
    let (state, place) = (&f.config.state, &f.config.place);
    let hangs = starts(state, place, "1.1.0", 5, Duration::from_millis(30));
    let end = Instant::now() + Duration::from_secs(120);
    while state.load().unhealthy.is_empty() {
        assert!(Instant::now() < end, "nobody noticed");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(hangs);
    let Boot::RolledBack(event) = starts(state, place, "1.1.0", 5, LONG) else {
        panic!("however many starts it has")
    };
    assert!(event.reason.contains("within"), "{}", event.reason);
    assert_eq!(f.installed(), pairs(OLD));
}

/// The state is where pages of the app may write files.
#[test]
fn a_record_about_other_files_moves_nothing() {
    let f = Fixture::new(OLD);
    let home = f.dir.path().join("home");
    std::fs::create_dir_all(home.join("loot")).expect("a directory");
    std::fs::write(home.join("acme"), "mine").expect("written");
    std::fs::write(home.join("loot/acme"), "evil").expect("written");
    let write = |target: &std::path::Path, dir: &std::path::Path, name: &str| {
        let state = serde_json::json!({
            "phase": "pending", "from": "0.9.0", "to": "1.0.0", "starts": 9,
            "prev": {"kind": "tree", "target": target, "exe": home.join("loot/acme"), "dir": dir,
                     "placed": [name], "trashed": [name]},
        });
        let state = serde_json::to_vec(&state).expect("json");
        std::fs::create_dir_all(f.dir.path().join("state")).expect("a directory");
        std::fs::write(f.dir.path().join("state/state.json"), state).expect("written");
    };
    let app = f.app();
    let before = files(&home);
    for (target, dir, name) in [
        (&*home, &*home.join("loot"), "acme"),
        (&app, &home.join("loot"), "acme"),
        (&app, &app.join(".krate-prev"), "../home/acme"),
    ] {
        write(target, dir, name);
        assert!(matches!(start(&f, "1.0.0"), Boot::Normal), "{name}");
        assert_eq!((files(&home), f.installed()), (before.clone(), pairs(OLD)));
        assert_eq!(f.config.state.load().phase, Phase::Idle);
    }
}

/// Another copy of the app must not take the files away that the first one
/// keeps, nor install over it.
#[test]
fn copies_stay_out_of_each_others_way() {
    let mut f = updated();
    let kept = f.app().join(".krate-prev/acme");
    clean_up(&f.config.state, &f.config.place);
    assert!(kept.exists(), "an update waits");
    let first = start(&f, "1.1.0");
    f.config.version = "1.1.0".into();
    f.publish("1.2.0", "b.tar.gz", tar_gz(NEW));
    let mut update = check(&f.config, now()).expect("a feed").expect("newer");
    update.download(&mut |_, _| true).expect("downloaded");
    let e = update.apply(now()).expect_err("too early");
    assert!(e.to_string().contains("has just started"), "{e}");
    assert!(kept.exists());
    let Boot::Watched(guard) = first else {
        panic!("the first start is watched")
    };
    guard.confirm().expect("kept");
    update.apply(now()).expect("now it can");
}

#[test]
fn leftovers_go_away() {
    let f = Fixture::new(OLD);
    for name in [
        ".krate-old/a",
        ".krate-new-1.1.0/a",
        ".krate-failed/a",
        ".krate-prev/a",
    ] {
        let path = f.app().join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, "x").expect("written");
    }
    clean_up(&f.config.state, &f.config.place);
    assert_eq!(f.installed(), pairs(OLD));
}
