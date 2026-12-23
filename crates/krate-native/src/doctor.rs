//! `krate native doctor`: whether this machine has what the app of a project
//! needs. The checks see the machine through [`Machine`], so that tests can
//! give them another one.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::Project;
use crate::app::{Lookup, Target, effective};
use crate::placement::{self, Source};
use crate::rusthost::MIN_RUST;
use crate::step::program;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    /// Needed by this project, and missing or of no use.
    Fail,
    /// A problem that stops no build.
    Warn,
    /// Not found, and not needed by this project.
    Skip,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub group: &'static str,
    pub name: String,
    pub status: Status,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// The libraries of the webview.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub os: String,
    pub arch: String,
    pub items: Vec<Item>,
}

/// What a project needs of the machine.
#[derive(Debug, Clone, Default)]
pub struct Needs {
    pub go_host: bool,
    pub rust_host: bool,
    /// `native.host.runtime` and `native.host.version`.
    pub runtime: String,
    pub version: String,
    /// The runtimes of `native.host.islands`.
    pub islands: Vec<String>,
    /// `native.bundle.linux.formats`.
    pub linux: Vec<String>,
    /// `native.bundle.windows.installer`.
    pub windows: String,
    /// `native.renderer`, when it is not the webview.
    pub renderer: String,
}

impl Needs {
    pub fn of(project: &Project<'_>) -> Self {
        let native = effective(project.config);
        let modules = placement::analyze(project).modules;
        let go = |m: &crate::HostModule| m.whole == Some(Source::GoFile);
        let rust = |m: &crate::HostModule| m.whole == Some(Source::RustFile);
        let mut islands: Vec<String> = native.host.islands.iter().map(|(_, r)| r.clone()).collect();
        islands.sort();
        Self {
            go_host: modules.iter().any(go),
            rust_host: modules.iter().any(rust),
            runtime: native.host.runtime.clone(),
            version: native.host.version.clone(),
            islands,
            linux: native.bundle.linux.formats.clone(),
            windows: native.bundle.windows.installer.clone(),
            renderer: Some(native.renderer)
                .filter(|r| r != "webview")
                .unwrap_or_default(),
        }
    }
}

/// What `krate-shell --doctor` prints.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShellReport {
    pub schema: u32,
    pub os: String,
    pub arch: String,
    pub os_version: String,
    pub webview: Webview,
    pub display: Display,
    /// What the shell can draw pages with next to the webview.
    pub renderers: BTreeMap<String, RendererReport>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RendererReport {
    pub webview: Webview,
    pub display: Display,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Webview {
    pub name: String,
    pub version: String,
    pub min_version: String,
    pub ok: bool,
    pub libraries: Vec<String>,
    pub error: String,
    pub hint: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Display {
    pub available: bool,
    pub detail: String,
}

pub trait Machine {
    fn target(&self) -> Target;
    fn var(&self, name: &str) -> Option<String>;
    /// Finds a program in PATH.
    fn program(&self, name: &str) -> Option<PathBuf>;
    /// What a program prints.
    fn output(&self, program: &Path, args: &[&str]) -> Result<String, String>;
    fn shell(&self) -> Result<PathBuf, String>;
}

/// The machine this runs on.
pub struct Here {
    /// Where the shell is looked for.
    pub lookup: Lookup,
}

impl Machine for Here {
    fn target(&self) -> Target {
        Target::default()
    }

    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn program(&self, name: &str) -> Option<PathBuf> {
        program(name)
    }

    fn output(&self, program: &Path, args: &[&str]) -> Result<String, String> {
        const PATIENCE: Duration = Duration::from_secs(30);
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let since = Instant::now();
        // They print a line or two, which every pipe has room for.
        while matches!(child.try_wait(), Ok(None)) {
            if since.elapsed() > PATIENCE {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {}s", PATIENCE.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            return Ok(said);
        }
        let why = String::from_utf8_lossy(&out.stderr);
        Err(format!("{}: {}", out.status, why.trim()))
    }

    fn shell(&self) -> Result<PathBuf, String> {
        self.lookup.find(&Target::default())
    }
}

struct Checker<'c> {
    needs: &'c Needs,
    machine: &'c dyn Machine,
    target: Target,
    items: Vec<Item>,
}

/// Checks a machine for a project.
pub fn run(needs: &Needs, machine: &dyn Machine) -> Report {
    let target = machine.target();
    let mut checker = Checker {
        needs,
        machine,
        target: target.clone(),
        items: Vec::new(),
    };
    checker.go();
    checker.rust();
    checker.shell();
    checker.runtimes();
    checker.packaging();
    Report {
        os: target.os,
        arch: target.arch,
        items: checker.items,
    }
}

fn first_line(text: &str) -> &str {
    text.trim().lines().next().unwrap_or_default().trim_end()
}

/// The version in what a runtime prints for `--version`.
fn version(text: &str) -> &str {
    let line = first_line(text);
    let words = line.split_whitespace().map(|w| w.trim_start_matches('v'));
    let mut numbers = words.filter(|w| w.starts_with(|c: char| c.is_ascii_digit()));
    numbers.next().unwrap_or(line)
}

impl Checker<'_> {
    fn add(&mut self, group: &'static str, name: &str, status: Status, detail: String, hint: &str) {
        self.items.push(Item {
            group,
            name: name.into(),
            status,
            detail,
            hint: hint.into(),
            paths: Vec::new(),
        });
    }

    fn go(&mut self) {
        let why = if self.needs.go_host {
            "the app has Go host code, which is compiled with go"
        } else {
            "only Go host code needs it, and the app has none"
        };
        let Some(path) = self.machine.program("go") else {
            let (status, hint) = if self.needs.go_host {
                (Status::Fail, "install Go from https://go.dev/dl")
            } else {
                (Status::Skip, "")
            };
            let detail = format!("not found on PATH; {why}");
            return self.add("toolchain", "Go", status, detail, hint);
        };
        let said = self.machine.output(&path, &["version"]);
        let found = said.as_deref().ok().map(first_line);
        let found = found.and_then(|line| line.split_whitespace().nth(2));
        let shown = path.display();
        let detail = found.map_or_else(|| shown.to_string(), |v| format!("{v} ({shown})"));
        self.add(
            "toolchain",
            "Go",
            Status::Ok,
            format!("{detail}; {why}"),
            "",
        );
    }

    fn rust(&mut self) {
        let why = if self.needs.rust_host {
            "the app has Rust host code, which is compiled with cargo"
        } else {
            "only Rust host code needs it, and the app has none"
        };
        let (missing, hint) = if self.needs.rust_host {
            (Status::Fail, "install Rust from https://rustup.rs")
        } else {
            (Status::Skip, "")
        };
        let Some(path) = self.machine.program("cargo") else {
            let detail = format!("not found on PATH; {why}");
            return self.add("toolchain", "Rust", missing, detail, hint);
        };
        let said = self.machine.output(&path, &["--version"]);
        let shown = path.display();
        let (status, detail, hint) = match &said {
            Ok(text) => {
                let found = version(text);
                let mut numbers = found.split('.').map(|n| n.parse().unwrap_or(0));
                let have = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
                let (major, minor) = MIN_RUST;
                if have < MIN_RUST {
                    let detail = format!("{found} ({shown}) is older than {major}.{minor}; {why}");
                    (missing, detail, "run `rustup update stable`")
                } else {
                    (Status::Ok, format!("{found} ({shown}); {why}"), "")
                }
            }
            Err(e) => (missing, format!("{shown} does not run: {e}; {why}"), hint),
        };
        self.add("toolchain", "Rust", status, detail, hint);
    }

    fn shell(&mut self) {
        let path = match self.machine.shell() {
            Ok(path) => path,
            Err(why) => {
                self.add("shell", "krate-shell", Status::Fail, why, "");
                let why = "not checked: krate-shell --doctor looks for the webview";
                return self.add("shell", "webview", Status::Warn, why.into(), "");
            }
        };
        let shown = path.display().to_string();
        self.add("shell", "krate-shell", Status::Ok, shown, "");
        let said = self.machine.output(&path, &["--doctor"]);
        let report = said.and_then(|text| {
            let report: ShellReport = serde_json::from_str(text.trim())
                .map_err(|e| format!("it printed something that is no report: {e}"))?;
            if report.schema == 0 {
                return Err("its report has no schema version".into());
            }
            Ok(report)
        });
        let report = match report {
            Ok(report) => report,
            Err(why) => {
                let hint = "the shell may be for another system or processor: take the one of the @krate/core package for this machine";
                let why = format!("krate-shell --doctor failed: {why}");
                return self.add("shell", "webview", Status::Fail, why, hint);
            }
        };
        let Target { os, arch } = &self.target;
        if !report.os.is_empty() && (report.os != *os || report.arch != *arch) {
            let (of, on) = (&report.os, &report.arch);
            let why = format!("the shell is built for {of}/{on}, this machine is {os}/{arch}");
            self.add("shell", "krate-shell target", Status::Warn, why, "");
        }
        let wanted = &self.needs.renderer;
        if wanted.is_empty() {
            return self.webview(report);
        }
        // This app needs no webview.
        match report.renderers.get(wanted).cloned() {
            Some(RendererReport { webview, display }) => self.webview(ShellReport {
                webview,
                display,
                ..report
            }),
            None => {
                let why = format!("this krate-shell has no {wanted} renderer");
                let hint = "take krate-shell-native, or --renderer webview";
                self.add("webview", "renderer", Status::Fail, why, hint);
            }
        }
    }

    fn webview(&mut self, report: ShellReport) {
        let view = report.webview;
        let name = if view.name.is_empty() {
            "webview"
        } else {
            &*view.name
        };
        if view.ok {
            let mut detail = view.version.clone();
            if !view.min_version.is_empty() {
                let _ = write!(detail, " (needs {} or newer)", view.min_version);
            }
            if !report.os_version.is_empty() {
                let system = match &*self.target.os {
                    "darwin" => "macOS ",
                    "windows" => "Windows ",
                    _ => "",
                };
                let _ = write!(detail, "; {system}{}", report.os_version);
            }
            self.add("webview", name, Status::Ok, detail, "");
            if let Some(item) = self.items.last_mut() {
                item.paths = view.libraries;
            }
        } else {
            let why = if view.error.is_empty() {
                "not usable".into()
            } else {
                view.error.clone()
            };
            self.add("webview", name, Status::Fail, why, &view.hint);
        }
        let Display { available, detail } = report.display;
        let (status, hint) = if available {
            (Status::Ok, "")
        } else {
            let hint = "windows cannot open here; builds and --browser still work";
            (Status::Warn, hint)
        };
        self.add("webview", "display", status, detail, hint);
    }

    fn runtimes(&mut self) {
        let needs = self.needs;
        let mut wanted = vec![(&*needs.runtime, "native.host.runtime")];
        wanted.extend(needs.islands.iter().map(|r| (&**r, "native.host.islands")));
        let mut seen = Vec::new();
        for (runtime, why) in wanted {
            if ["", crate::host::QUICKJS].contains(&runtime) || seen.contains(&runtime) {
                continue;
            }
            seen.push(runtime);
            if runtime == crate::host::SCRIPTC {
                self.scriptc(why);
            } else {
                self.runtime(runtime, why);
            }
        }
        if seen.is_empty() {
            let detail = "built into the shell; no other runtime is needed";
            self.add("runtimes", "quickjs", Status::Ok, detail.into(), "");
        }
    }

    fn runtime(&mut self, name: &str, why: &str) {
        let var = format!("KRATE_{}", name.to_uppercase());
        let given = self.machine.var(&var).map(PathBuf::from);
        let from = if given.is_some() { &*var } else { "PATH" };
        let Some(path) = given.or_else(|| self.machine.program(name)) else {
            let detail = format!("not found on PATH (selected by {why})");
            let hint = format!("install {name} or set {var} to its executable");
            return self.add("runtimes", name, Status::Fail, detail, &hint);
        };
        let shown = path.display();
        let said = match self.machine.output(&path, &["--version"]) {
            Ok(said) => said,
            Err(e) => {
                let detail = format!("cannot run {shown} --version: {e}");
                let hint = format!("check that the file is a {name} executable");
                return self.add("runtimes", name, Status::Fail, detail, &hint);
            }
        };
        let have = version(&said);
        let wanted = &*self.needs.version;
        if name == self.needs.runtime && !crate::release::is_version(wanted, have) {
            let detail = format!("version {have}, but native.host.version is {wanted:?}");
            let hint = format!(
                "install the pinned version, point {var} at it, or change native.host.version"
            );
            return self.add("runtimes", name, Status::Fail, detail, &hint);
        }
        let detail = format!("{have} ({shown}, from {from})");
        self.add("runtimes", name, Status::Ok, detail, "");
    }

    fn scriptc(&mut self, why: &str) {
        let Some(path) = self.machine.program("scriptc") else {
            let detail = format!("not found on PATH (selected by {why})");
            let hint = "npm install -g scriptc (needs Node 24 or later)";
            return self.add("runtimes", "scriptc", Status::Fail, detail, hint);
        };
        let shown = path.display().to_string();
        self.add("runtimes", "scriptc", Status::Ok, shown, "");
        let name = "scriptc linker";
        if let Some(given) = self.machine.var("SCRIPTC_LINKER") {
            let detail = format!("SCRIPTC_LINKER={given}");
            return self.add("runtimes", name, Status::Ok, detail, "");
        }
        let linker = if self.target.os == "windows" {
            "zig"
        } else {
            "clang"
        };
        match self.machine.program(linker) {
            Some(path) => {
                let shown = path.display().to_string();
                self.add("runtimes", name, Status::Ok, shown, "");
            }
            None => {
                let detail = format!("{linker} not found on PATH");
                let hint = format!("install {linker}, or set SCRIPTC_LINKER");
                self.add("runtimes", name, Status::Fail, detail, &hint);
            }
        }
    }

    /// A program that packages need. `needed` says whether the config asks for
    /// one of those.
    fn tool(&mut self, name: &str, needed: bool, why: &str) {
        let (status, detail) = match self.machine.program(name) {
            Some(path) => (Status::Ok, path.display().to_string()),
            None => {
                let status = if needed { Status::Fail } else { Status::Skip };
                (status, format!("not found on PATH; {why}"))
            }
        };
        self.add("packaging", name, status, detail, "");
    }

    fn packaging(&mut self) {
        let needs = self.needs;
        let linux = |format: &str| needs.linux.iter().any(|f| f == format);
        let nsis = "builds the NSIS installer (native.bundle.windows.installer)";
        let sign_windows = "optional: signs Windows packages off Windows";
        match &*self.target.os {
            "linux" => {
                let why = "builds the .AppImage (native.bundle.linux.formats)";
                self.tool("appimagetool", linux("appimage"), why);
                let why = "builds the .flatpak bundle (native.bundle.linux.formats)";
                self.tool("flatpak-builder", linux("flatpak"), why);
                let why = "optional: checks the AppStream metainfo of a Flatpak";
                self.tool("appstreamcli", false, why);
                let why = "builds the .snap (native.bundle.linux.formats)";
                self.tool("snapcraft", linux("snap"), why);
                self.tool("gpg", false, "optional: signs packages (--gpg-key)");
                self.tool(
                    "makensis",
                    false,
                    "optional: builds NSIS installers for Windows from Linux",
                );
                self.tool("osslsigncode", false, sign_windows);
            }
            "darwin" => {
                self.tool("hdiutil", true, "builds the .dmg");
                let why = "optional: signs the app (krate native sign)";
                self.tool("codesign", false, why);
                let why = "optional: builds the .pkg of the Mac App Store (krate native package --target mas)";
                self.tool("productbuild", false, why);
                let why = "optional: runs notarytool (krate native notarize)";
                self.tool("xcrun", false, why);
                let why = "optional: builds NSIS installers for Windows";
                self.tool("makensis", false, why);
                self.tool("osslsigncode", false, sign_windows);
            }
            "windows" => {
                self.tool("makensis", needs.windows == "nsis", nsis);
                let why = "optional: signs .exe and .msix files (krate native sign)";
                self.tool("signtool", false, why);
                let why = "optional: in the place of signtool";
                self.tool("osslsigncode", false, why);
            }
            _ => {}
        }
    }
}

impl Report {
    /// The names of what the project needs and the machine does not have.
    pub fn missing(&self) -> Vec<&str> {
        let missing = self.items.iter().filter(|i| i.status == Status::Fail);
        missing.map(|i| &*i.name).collect()
    }

    /// The report for people.
    pub fn text(&self) -> String {
        let mut out = format!("Krate Native doctor ({}/{})\n", self.os, self.arch);
        let mut last = "";
        for item in &self.items {
            if item.group != last {
                last = item.group;
                let title = match last {
                    "toolchain" => "Toolchain",
                    "shell" => "Shell",
                    "webview" => "Webview",
                    "runtimes" => "Host runtime",
                    _ => "Packaging and signing",
                };
                let _ = writeln!(out, "\n{title}");
            }
            let label = match item.status {
                Status::Ok => "ok",
                Status::Fail => "MISSING",
                Status::Warn => "warn",
                Status::Skip => "-",
            };
            let mut line = |label: &str, name: &str, text: &str| {
                let _ = writeln!(out, "  {label:<8} {name:<16} {text}");
            };
            line(label, &item.name, &item.detail);
            for path in &item.paths {
                line("", "", path);
            }
            let told = matches!(item.status, Status::Fail | Status::Warn);
            if told && !item.hint.is_empty() {
                line("", "", &format!("hint: {}", item.hint));
            }
        }
        let missing = self.missing();
        if missing.is_empty() {
            out.push_str("\nEverything this project needs is in place.\n");
        } else {
            let (n, names) = (missing.len(), missing.join(", "));
            let _ = writeln!(out, "\n{n} required item(s) missing: {names}");
        }
        out
    }
}
