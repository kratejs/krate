//! The line that says a newer krate exists. It comes from a cached lookup,
//! refreshed in the background at most once a day, so it never delays a
//! command.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Mutex, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use krate_config::Config;

use crate::cli::{C_RESET, C_YELLOW, VERSION, terminals};
use crate::versions;

const HOUR: u64 = 3600;
/// How long a lookup is good for.
const CHECK_EVERY: u64 = 24 * HOUR;
/// The longest a finishing command waits for its lookup, so short commands
/// refresh the cache too.
const EXIT_WAIT: Duration = Duration::from_millis(500);

/// The cached result of the last lookup (`{"checkedAt","latest"}`, the file
/// earlier releases wrote).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct State {
    /// Seconds since 1970, 0 for never.
    checked_at: u64,
    latest: String,
}

fn read_state(path: &Path) -> State {
    let Some(v) = std::fs::read(path)
        .ok()
        .and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok())
    else {
        return State::default();
    };
    State {
        checked_at: v["checkedAt"].as_str().and_then(parse_time).unwrap_or(0),
        latest: v["latest"].as_str().unwrap_or("").to_owned(),
    }
}

fn write_state(path: &Path, state: &State) {
    let mut doc = serde_json::json!({
        "checkedAt": krate_dev::devlog::log_time(state.checked_at * 1000),
    });
    if !state.latest.is_empty() {
        doc["latest"] = state.latest.as_str().into();
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Two commands may end at once.
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, doc.to_string()).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// An RFC 3339 time ("2026-12-22T10:00:00.5+01:00") in seconds since 1970.
fn parse_time(s: &str) -> Option<u64> {
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let days = krate_build::site::days_from_civil(
        num(0, 4)?,
        u32::try_from(num(5, 7)?).ok()?,
        u32::try_from(num(8, 10)?).ok()?,
    );
    let clock = num(11, 13)? * 3600 + num(14, 16)? * 60 + num(17, 19)?;
    let zone = s
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes() {
        b"Z" | b"z" => 0,
        [sign @ (b'+' | b'-'), ..] if zone.len() == 6 => {
            let n = zone[1..3].parse::<i64>().ok()? * 3600 + zone[4..6].parse::<i64>().ok()? * 60;
            if *sign == b'-' { -n } else { n }
        }
        _ => return None,
    };
    u64::try_from(days * 86400 + clock - offset).ok()
}

/// The version to announce, if any, and whether to ask the registry again.
fn plan(now: u64, state: &State, current: &str) -> (Option<String>, bool) {
    let newer = versions::compare(&state.latest, current).is_some_and(|o| o.is_gt());
    // A time ahead of the clock was written with a wrong one.
    let due = now.saturating_sub(state.checked_at) >= CHECK_EVERY || state.checked_at > now + HOUR;
    (newer.then(|| state.latest.clone()), due)
}

/// Commands that may print the line. Those whose output tools read (mcp,
/// config, inspect, explain, info) and those about versions stay quiet.
fn speaks(command: &str, json: bool) -> bool {
    !json
        && matches!(
            command,
            "build" | "dev" | "serve" | "preview" | "start" | "check" | "deploy" | "doctor"
        )
}

/// Off in CI and when a variable says so.
fn allowed(env: impl Fn(&str) -> Option<String>) -> bool {
    ["CI", "KRATE_NO_UPDATE_NOTIFIER", "NO_UPDATE_NOTIFIER"]
        .iter()
        .all(|k| {
            let v = env(k).unwrap_or_default().trim().to_ascii_lowercase();
            matches!(v.as_str(), "" | "0" | "false" | "no" | "off")
        })
}

fn state_path() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(p) = var("KRATE_UPDATE_CHECK_FILE") {
        return Some(p);
    }
    // Builds for working on krate have no release to compare with.
    if cfg!(debug_assertions) {
        return None;
    }
    let cache = if cfg!(windows) {
        var("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Caches")
    } else {
        var("XDG_CACHE_HOME")
            .filter(|p| p.is_absolute())
            .or_else(|| Some(var("HOME")?.join(".cache")))?
    };
    Some(cache.join("krate").join("update-check.json"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Asks the registry and stores the answer. After a failure (offline) the
/// known version stays and the next try is an hour away.
fn refresh(path: &Path, registry: &str) {
    let now = now();
    let state = match versions::lookup(registry, "latest", Duration::from_secs(3)) {
        Ok(latest) => State {
            checked_at: now,
            latest,
        },
        Err(_) => State {
            checked_at: (now + HOUR).saturating_sub(CHECK_EVERY),
            ..read_state(path)
        },
    };
    write_state(path, &state);
}

static RUNNING: Mutex<Option<Receiver<()>>> = Mutex::new(None);

/// Prints the line for a newer version and starts a lookup when one is due.
pub fn start(cfg: &Config, command: &str, json: bool) {
    static ONCE: Once = Once::new();
    let on = speaks(command, json)
        && cfg.update_notifier_enabled()
        && terminals().1
        && allowed(|k| std::env::var(k).ok());
    let Some(path) = on.then(state_path).flatten() else {
        return;
    };
    // krate dev loads the config again when it changes.
    ONCE.call_once(|| {
        let (newer, due) = plan(now(), &read_state(&path), VERSION);
        if let Some(latest) = newer {
            eprintln!(
                "  {C_YELLOW}Update available: krate v{VERSION} -> v{latest}. Run `krate upgrade` to update (silence with updateNotifier: false).{C_RESET}"
            );
        }
        if due {
            let (tx, rx) = std::sync::mpsc::channel();
            *RUNNING.lock().expect("update check") = Some(rx);
            std::thread::spawn(move || {
                refresh(&path, &versions::registry());
                let _ = tx.send(());
            });
        }
    });
}

/// Gives a lookup this command started a moment to store its result.
pub fn finish() {
    if let Some(rx) = RUNNING.lock().expect("update check").take() {
        let _ = rx.recv_timeout(EXIT_WAIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::tests::stub;

    #[test]
    fn times_of_both_compilers_are_read() {
        let t = parse_time("2026-12-22T10:00:00Z").unwrap();
        assert_eq!(parse_time("2026-12-22T11:00:00.123456789+01:00"), Some(t));
        assert_eq!(parse_time("2026-12-22T04:30:00.1-05:30"), Some(t));
        assert_eq!(
            krate_dev::devlog::log_time(t * 1000),
            "2026-12-22T10:00:00Z"
        );
        for bad in ["", "soon", "2026-12-22T10:00:00", "2026-12-22"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_newer_version_is_announced_and_old_answers_are_refreshed() {
        let day = CHECK_EVERY;
        let at = |checked_at, latest: &str| State {
            checked_at,
            latest: latest.into(),
        };
        let now = 100 * day;
        assert_eq!(plan(now, &State::default(), "0.5.0"), (None, true));
        assert_eq!(
            plan(now, &at(now - 60, "0.5.1"), "0.5.0"),
            (Some("0.5.1".into()), false)
        );
        assert_eq!(plan(now, &at(now - day, "0.5.0"), "0.5.0"), (None, true));
        assert_eq!(plan(now, &at(now + day, "0.4.0"), "0.5.0"), (None, true));
        assert_eq!(plan(now, &at(now, "0.5.0"), "0.6.0-rc.1"), (None, false));
    }

    #[test]
    fn it_stays_quiet_where_it_should() {
        assert!(speaks("build", false) && !speaks("build", true));
        assert!(!speaks("mcp", false) && !speaks("upgrade", false));
        let with =
            |key: &'static str, v: &'static str| allowed(move |k| (k == key).then(|| v.to_owned()));
        assert!(with("CI", "") && with("CI", "false") && with("OTHER", "1"));
        assert!(!with("CI", "true") && !with("NO_UPDATE_NOTIFIER", "1"));
    }

    #[test]
    fn a_failed_lookup_keeps_the_version_and_waits_an_hour() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("krate/update-check.json");
        let (url, _asked) = stub(200, r#"{"version":"9.9.9"}"#);
        refresh(&path, &url);
        let first = read_state(&path);
        assert_eq!(first.latest, "9.9.9");
        assert!(now() - first.checked_at < 60);
        let (url, _asked) = stub(500, "");
        refresh(&path, &url);
        let failed = read_state(&path);
        assert_eq!(failed.latest, "9.9.9");
        assert!(!plan(now(), &failed, "0.1.0").1);
        assert!(plan(now() + HOUR + 60, &failed, "0.1.0").1);
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
    }
}
