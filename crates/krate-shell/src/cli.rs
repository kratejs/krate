//! The command line of `krate-shell`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use krate_diag::paths::canonicalize;
use krate_native_proto::manifest::{MANIFEST_FILE, Manifest};
use serde::Serialize;

use crate::files::AppFiles;
use crate::scheme::Upstream;
use crate::shell::{Backends, Mode, RunOptions, log, run};

const USAGE: &str =
    "usage: krate-shell [--browser] [--addr 127.0.0.1:0] [--dev] [--pages <url>] [appDir] [files and URLs...]
       krate-shell --doctor

  --browser   serve on a loopback port behind a session token instead of opening a window
  --addr      browser-mode listen address (default 127.0.0.1:0)
  --dev       developer tools, stack traces, and control commands on stdin
  --pages     with --dev, the dev server that builds the pages of the app
  --version   print the name and version of the app, or of a shell without one
  --doctor    print a JSON report of the system webview and display, then exit
";

#[derive(Debug, PartialEq, Eq)]
struct Args {
    browser: bool,
    addr: String,
    dev: bool,
    pages: Option<Upstream>,
    doctor: bool,
    version: bool,
    /// The app directory, when the first argument is one.
    app: Option<PathBuf>,
}

/// Parses the shell's own flags. What follows `--` or the first other
/// argument belongs to the app. `None` asks for help.
fn parse(args: &[OsString]) -> Result<Option<Args>, String> {
    let mut out = Args {
        browser: false,
        addr: "127.0.0.1:0".into(),
        dev: false,
        pages: None,
        doctor: false,
        version: false,
        app: None,
    };
    // Older macOS versions add "-psn_<n>_<n>" when Finder starts an app.
    let mut args = args
        .iter()
        .filter(|a| !a.to_string_lossy().starts_with("-psn_"));
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text == "--" {
            break;
        }
        let Some(flag) = text.strip_prefix('-').filter(|f| !f.is_empty()) else {
            out.app = Some(PathBuf::from(arg)).filter(|p| is_app_dir(p));
            break;
        };
        let flag = flag.strip_prefix('-').unwrap_or(flag);
        let (name, value) = match flag.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (flag, None),
        };
        let switch = |value: Option<String>| match value.as_deref() {
            None | Some("true" | "1") => Ok(true),
            Some("false" | "0") => Ok(false),
            Some(v) => Err(format!("invalid value {v:?} for --{name}")),
        };
        match name {
            "browser" => out.browser = switch(value)?,
            "dev" => out.dev = switch(value)?,
            "doctor" => out.doctor = switch(value)?,
            "version" => out.version = switch(value)?,
            "addr" => {
                let next = || args.next().map(|a| a.to_string_lossy().into_owned());
                out.addr = value.or_else(next).ok_or("--addr needs a value")?;
            }
            "pages" => {
                let next = || args.next().map(|a| a.to_string_lossy().into_owned());
                let url = value.or_else(next).ok_or("--pages needs a value")?;
                out.pages = Some(Upstream::parse(&url)?);
            }
            "h" | "help" => return Ok(None),
            _ => return Err(format!("unknown flag --{name}")),
        }
    }
    if out.pages.is_some() && !out.dev {
        return Err("--pages needs --dev".into());
    }
    Ok(Some(out))
}

/// Whether `dir` holds an app, as opposed to a file the app should open.
fn is_app_dir(dir: &Path) -> bool {
    dir.join(MANIFEST_FILE).is_file()
}

/// Where a built app keeps its files: `app` next to the executable, or in the
/// resources of a macOS bundle.
fn own_app_dir(exe: &Path) -> PathBuf {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let contents = dir.parent().unwrap_or(Path::new("."));
    if dir.ends_with("Contents/MacOS") {
        return contents.join("Resources").join("app");
    }
    dir.join("app")
}

/// Refuses what a distributed app must not do. An executable with an app next
/// to it runs only that app, and takes `--dev` only when the app was built
/// with `native.debug`. Otherwise whoever can start it could run code of their
/// own, or drive its pages, under the app's identity: its code signature,
/// keychain items and camera or microphone consent.
fn check_launch(exe: &Path, app: Option<&Path>, dev: bool) -> Result<(), String> {
    let own = own_app_dir(exe);
    if !is_app_dir(&own) {
        return Ok(());
    }
    let name = name_of(exe);
    if let Some(app) = app
        && !matches!((canonicalize(app), canonicalize(&own)), (Ok(a), Ok(b)) if a == b)
    {
        return Err(format!(
            "{name} is a distributed app; it runs the app next to it ({}), not another app directory ({}). Run other apps with krate-shell",
            own.display(),
            app.display()
        ));
    }
    if dev {
        check_dev(&AppFiles::Dir(own), &name)?;
    }
    Ok(())
}

fn name_of(exe: &Path) -> std::borrow::Cow<'_, str> {
    exe.file_name().unwrap_or_default().to_string_lossy()
}

fn manifest_of(files: &AppFiles) -> Result<Manifest, String> {
    let json = files.read(MANIFEST_FILE).map_err(|e| e.to_string())?;
    Manifest::parse(&json, MANIFEST_FILE, &Arc::default())
}

/// Refuses `--dev` for an app that people have.
fn check_dev(files: &AppFiles, name: &str) -> Result<(), String> {
    if manifest_of(files)?.debug {
        return Ok(());
    }
    Err(format!(
        "--dev is not available in a distributed app: it would let whoever starts {name} run script in its pages. Use krate native dev, run krate-shell --dev with the app directory, or build with native.debug"
    ))
}

/// The files of the app to run. A program with an app in it runs that one and
/// no other, for the reasons of [`check_launch`]; a directory in the arguments
/// is then something the app may open.
fn find_app(exe: &Path, args: &mut Args) -> Result<AppFiles, String> {
    if let Some(files) = AppFiles::own() {
        let files = files?;
        if args.dev {
            check_dev(&files, &name_of(exe))?;
        }
        return Ok(files);
    }
    check_launch(exe, args.app.as_deref(), args.dev)?;
    let dir = args.app.take().unwrap_or_else(|| own_app_dir(exe));
    Ok(AppFiles::Dir(dir))
}

/// Writes one protocol line. A closed stdout is not our problem.
fn print_line(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn print_doctor(backends: Backends) -> Result<(), String> {
    #[derive(Serialize)]
    struct Report {
        schema: u32,
        shell: &'static str,
        #[serde(flatten)]
        info: krate_native_platform::probe::Info,
        /// What this shell can draw pages with, next to the webview.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        renderers: BTreeMap<&'static str, krate_native_platform::probe::Info>,
    }
    let report = Report {
        schema: 1,
        shell: concat!("krate-shell ", env!("CARGO_PKG_VERSION"), " (rust)"),
        info: krate_native_platform::probe(),
        renderers: backends.iter().map(|b| (b.name(), b.probe())).collect(),
    };
    print_line(&serde_json::to_string(&report).map_err(|e| e.to_string())?);
    Ok(())
}

/// The whole `main` of the binary, with what it has to draw pages next to the
/// webview of the system. Must be called on the main thread.
pub fn main(args: Vec<OsString>, backends: Backends) -> ExitCode {
    let mut args = match parse(&args) {
        Ok(Some(args)) => args,
        Ok(None) => {
            eprint!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprint!("krate-shell: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let fail = |code: u8, e: String| {
        log(e);
        ExitCode::from(code)
    };
    if args.doctor {
        return print_doctor(backends).map_or_else(|e| fail(1, e), |()| ExitCode::SUCCESS);
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => canonicalize(&exe).unwrap_or(exe),
        Err(e) => return fail(1, format!("finding the executable: {e}")),
    };
    let files = match find_app(&exe, &mut args) {
        Ok(files) => files,
        Err(e) => return fail(2, e),
    };
    if args.version {
        let app = manifest_of(&files).map(|m| format!("{} {}", m.product_name, m.version));
        print_line(
            &app.unwrap_or_else(|_| concat!("krate-shell ", env!("CARGO_PKG_VERSION")).into()),
        );
        return ExitCode::SUCCESS;
    }
    let result = run(RunOptions {
        files,
        mode: if args.browser {
            Mode::Browser(args.addr)
        } else {
            Mode::Window
        },
        dev: args.dev,
        pages: args.pages,
        out: Arc::new(print_line),
        backends,
    });
    result.map_or_else(|e| fail(1, e), |()| ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn app(dir: &Path, debug: bool) -> PathBuf {
        fs::create_dir_all(dir).expect("dir");
        let json = format!(r#"{{"appId":"com.acme.app","debug":{debug}}}"#);
        fs::write(dir.join(MANIFEST_FILE), json).expect("manifest");
        dir.to_owned()
    }

    #[test]
    fn a_distributed_app_refuses_dev_and_other_apps() {
        let root = tempfile::tempdir().expect("temp dir");
        let other = app(&root.path().join("other"), false);
        let bare = root.path().join("bin/krate-shell");
        assert_eq!(
            check_launch(&bare, Some(&other), true),
            Ok(()),
            "a bare shell runs any app"
        );

        let exe = root.path().join("My App \u{e9}/MyApp");
        let own = app(&own_app_dir(&exe), false);
        assert_eq!(check_launch(&exe, None, false), Ok(()));
        assert_eq!(
            check_launch(&exe, Some(&own.join("../app")), false),
            Ok(()),
            "its own app by another path"
        );
        assert!(
            check_launch(&exe, Some(&other), false)
                .expect_err("foreign")
                .contains("distributed app")
        );
        assert!(
            check_launch(&exe, None, true)
                .expect_err("dev")
                .contains("--dev is not available")
        );
        app(&own, true);
        assert_eq!(
            check_launch(&exe, None, true),
            Ok(()),
            "native.debug allows it"
        );

        let mac = root.path().join("X.app/Contents/MacOS/X");
        assert_eq!(
            own_app_dir(&mac),
            root.path().join("X.app/Contents/Resources/app")
        );
    }

    #[test]
    fn flags_and_files() {
        let root = tempfile::tempdir().expect("temp dir");
        let dir = app(&root.path().join("a"), false);
        let run = |list: &[&str]| parse(&list.iter().map(OsString::from).collect::<Vec<_>>());
        let path = dir.to_str().expect("utf-8");
        let a = run(&["--dev", "-browser", "--addr=127.0.0.1:81", path, "--doctor"])
            .expect("valid")
            .expect("not help");
        assert_eq!(
            (a.dev, a.browser, a.doctor, a.addr.as_str()),
            (true, true, false, "127.0.0.1:81")
        );
        assert_eq!(a.app.as_ref(), Some(&dir));
        let a = run(&["-psn_0_1", "--addr", "x", "notes.txt"])
            .expect("valid")
            .expect("not help");
        assert_eq!(
            (a.addr.as_str(), a.app),
            ("x", None),
            "a file is for the app to open"
        );
        let pages = run(&["--dev", "--pages", "http://127.0.0.1:3000/", path]);
        let pages = pages.expect("valid").expect("not help").pages;
        assert_eq!(pages, Upstream::parse("127.0.0.1:3000").ok());
        for bad in ["http://192.168.0.2:3000", "http://127.0.0.1", "https://a.b"] {
            assert!(run(&["--dev", "--pages", bad]).is_err(), "{bad}");
        }
        assert!(run(&["--pages", "http://127.0.0.1:3000"]).is_err());
        assert!(!run(&["--", "--dev"]).expect("valid").expect("not help").dev);
        assert_eq!(run(&["--help"]), Ok(None));
        assert!(
            run(&["--nope"]).is_err()
                && run(&["--dev=maybe"]).is_err()
                && run(&["--addr"]).is_err()
        );
    }
}
