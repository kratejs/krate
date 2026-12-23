use std::path::{Path, PathBuf};

use krate_native::app::Target;
use krate_native::doctor::{Machine, Needs, Status, run};

/// A machine that has these programs.
struct Fake {
    os: &'static str,
    programs: &'static [&'static str],
    shell: Result<&'static str, &'static str>,
    vars: &'static [(&'static str, &'static str)],
}

const REPORT: &str = r#"{"schema":1,"shell":"krate-shell 1","os":"linux","arch":"amd64","osVersion":"Debian 13","webview":{"name":"WebKitGTK","present":true,"version":"2.50","minVersion":"2.40","ok":true,"libraries":["/lib/webkit.so"]},"display":{"available":false,"detail":"no DISPLAY"},"renderers":{"native":{"webview":{"name":"Krate native renderer","ok":true,"version":"1"},"display":{"available":true}}}}"#;

impl Machine for Fake {
    fn target(&self) -> Target {
        Target {
            os: self.os.into(),
            arch: "amd64".into(),
        }
    }
    fn var(&self, name: &str) -> Option<String> {
        let found = self.vars.iter().find(|(n, _)| *n == name)?;
        Some(found.1.into())
    }
    fn program(&self, name: &str) -> Option<PathBuf> {
        let there = self.programs.contains(&name);
        there.then(|| Path::new("/bin").join(name))
    }
    fn output(&self, program: &Path, args: &[&str]) -> Result<String, String> {
        match (&*program.to_string_lossy().replace('\\', "/"), args) {
            ("/bin/go", ["version"]) => Ok("go version go1.26.1 linux/amd64\n".into()),
            ("/bin/cargo", ["--version"]) => Ok("cargo 1.90.0 (840b83a10 2025-07-30)\n".into()),
            ("/bin/node", ["--version"]) => Ok("v22.4.1\n".into()),
            ("/bin/deno", ["--version"]) => Ok("deno 2.1.4 (stable)\nv8 13\n".into()),
            ("/shell", ["--doctor"]) => Ok(REPORT.into()),
            (other, _) => Err(format!("{other} does not run")),
        }
    }
    fn shell(&self) -> Result<PathBuf, String> {
        self.shell.map(PathBuf::from).map_err(Into::into)
    }
}

const PLAIN: Fake = Fake {
    os: "linux",
    programs: &[],
    shell: Ok("/shell"),
    vars: &[],
};

fn status(needs: &Needs, machine: &Fake, name: &str) -> (Status, String) {
    let report = run(needs, machine);
    let item = report.items.iter().find(|i| i.name == name);
    let item = item.unwrap_or_else(|| panic!("no {name} in {}", report.text()));
    (item.status, item.detail.clone())
}

#[test]
fn an_app_without_wishes_needs_only_the_shell() {
    let report = run(&Needs::default(), &PLAIN);
    assert_eq!(report.missing(), Vec::<&str>::new());
    let text = report.text();
    for line in [
        "Krate Native doctor (linux/amd64)",
        "  -        Go               not found on PATH; only Go host code needs it",
        "  ok       WebKitGTK        2.50 (needs 2.40 or newer); Debian 13",
        "                            /lib/webkit.so",
        "  warn     display          no DISPLAY",
        "  ok       quickjs          built into the shell",
        "Everything this project needs is in place.",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    let json = serde_json::to_value(&report).expect("JSON");
    assert_eq!(json["os"], "linux");
    assert_eq!(json["items"][0]["group"], "toolchain");
    assert_eq!(json["items"][0]["status"], "skip");
}

#[test]
fn what_the_config_asks_for_is_required() {
    let needs = Needs {
        go_host: true,
        rust_host: true,
        runtime: "node".into(),
        version: "22".into(),
        islands: vec!["deno".into(), "node".into()],
        linux: vec!["deb".into(), "appimage".into()],
        windows: "nsis".into(),
        renderer: String::new(),
    };
    assert_eq!(
        run(&needs, &PLAIN).missing(),
        ["Go", "Rust", "node", "deno", "appimagetool"]
    );
    let has = Fake {
        programs: &["go", "cargo", "node", "deno", "appimagetool"],
        ..PLAIN
    };
    assert_eq!(run(&needs, &has).missing(), Vec::<&str>::new());
    let (_, go) = status(&needs, &has, "Go");
    assert!(go.starts_with("go1.26.1 ("), "{go}");
    let (_, rust) = status(&needs, &has, "Rust");
    assert!(rust.starts_with("1.90.0 ("), "{rust}");
    let (_, deno) = status(&needs, &has, "deno");
    assert!(deno.starts_with("2.1.4 ("), "{deno}");

    let pinned = Needs {
        version: "24".into(),
        ..needs.clone()
    };
    let (found, why) = status(&pinned, &has, "node");
    assert_eq!(found, Status::Fail);
    assert_eq!(why, "version 22.4.1, but native.host.version is \"24\"");
    let windows = Fake {
        os: "windows",
        ..PLAIN
    };
    assert_eq!(status(&needs, &windows, "makensis").0, Status::Fail);
}

#[test]
fn a_variable_names_the_runtime() {
    let needs = Needs {
        runtime: "bun".into(),
        ..Needs::default()
    };
    let machine = Fake {
        vars: &[("KRATE_BUN", "/bin/node")],
        ..PLAIN
    };
    let (found, detail) = status(&needs, &machine, "bun");
    assert_eq!(found, Status::Ok);
    assert!(detail.ends_with("from KRATE_BUN)"), "{detail}");
}

#[test]
fn a_shell_that_is_not_there_or_does_not_run() {
    let none = Fake {
        shell: Err("no krate-shell for linux/amd64 found"),
        ..PLAIN
    };
    let report = run(&Needs::default(), &none);
    assert_eq!(report.missing(), ["krate-shell"]);
    let broken = Fake {
        shell: Ok("/other"),
        ..PLAIN
    };
    assert_eq!(run(&Needs::default(), &broken).missing(), ["webview"]);
    let elsewhere = Fake {
        os: "darwin",
        programs: &["hdiutil"],
        ..PLAIN
    };
    let report = run(&Needs::default(), &elsewhere);
    let text = report.text();
    assert!(text.contains("built for linux/amd64, this machine is darwin/amd64"));
}

#[test]
fn an_app_with_another_renderer_needs_no_webview() {
    let needs = |renderer: &str| Needs {
        renderer: renderer.into(),
        ..Needs::default()
    };
    let names = |needs: &Needs| {
        let report = run(needs, &PLAIN);
        let of = report.items.iter().filter(|i| i.group == "webview");
        of.map(|i| (i.name.clone(), i.status)).collect::<Vec<_>>()
    };
    let native = names(&needs("native"));
    let want = [
        ("Krate native renderer", Status::Ok),
        ("display", Status::Ok),
    ];
    assert_eq!(native, want.map(|(n, s)| (n.to_owned(), s)));
    let other = names(&needs("other"));
    assert_eq!(other, [("renderer".to_owned(), Status::Fail)]);
}
