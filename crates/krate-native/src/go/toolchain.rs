//! The Go toolchain of the user: which version runs in the project, and what it
//! has to download first.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_diag::Diagnostic;

use super::step::{self, Step};
use super::{NATIVE_MODULE, NEED_GO, failed};

const INSTALL: &str = "https://go.dev/doc/install";

/// A Go version in the order of the go command: 1.21, which is a version of the
/// language, comes before 1.21rc1, and that before 1.21.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    major: u32,
    minor: u32,
    rest: Rest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rest {
    Language,
    Alpha(u32),
    Beta(u32),
    Candidate(u32),
    Patch(u32),
}

/// The number at the start of a text, and the rest.
fn number(text: &str) -> Option<(u32, &str)> {
    let end = text.find(|c: char| !c.is_ascii_digit());
    let (digits, rest) = text.split_at(end.unwrap_or(text.len()));
    Some((digits.parse().ok()?, rest))
}

/// Makes the rest of a version from its number.
type Stage = fn(u32) -> Rest;

impl Version {
    /// Reads `go1.26.1`, `1.26` or `1.26rc1`, whatever comes behind it. A build
    /// of an unfinished Go has no version.
    fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        let (major, left) = number(text.strip_prefix("go").unwrap_or(text))?;
        let (minor, left) = number(left.strip_prefix('.')?)?;
        let stages: [(&str, Stage); 4] = [
            (".", Rest::Patch),
            ("alpha", Rest::Alpha),
            ("beta", Rest::Beta),
            ("rc", Rest::Candidate),
        ];
        let rest = stages.iter().find_map(|(name, stage)| {
            let (n, _) = number(left.strip_prefix(name)?)?;
            Some(stage(n))
        });
        Some(Self {
            major,
            minor,
            rest: rest.unwrap_or(Rest::Language),
        })
    }
}

/// The lines of a `go.mod` or `go.work`, as words, with the directive of a
/// block in front of each line in it.
fn directives(text: &str) -> Vec<Vec<&str>> {
    let mut out = Vec::new();
    let mut block = None;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or_default();
        let mut words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            [] => continue,
            [")"] => block = None,
            [name, "("] => block = Some(name),
            [one] if one.ends_with('(') => block = Some(&one[..one.len() - 1]),
            _ => {
                if let Some(name) = block {
                    words.insert(0, name);
                }
                out.push(words);
            }
        }
    }
    out
}

/// The version of a module that a `go.mod` requires, and whether something
/// replaces the module.
pub(super) fn required<'t>(go_mod: &'t str, module: &str) -> (Option<&'t str>, bool) {
    let all = directives(go_mod);
    let version = all.iter().find_map(|d| match d[..] {
        ["require", name, version, ..] if name == module => Some(version),
        _ => None,
    });
    let replaced = all
        .iter()
        .any(|d| matches!(d[..], ["replace", name, ..] if name == module));
    (version, replaced)
}

/// Whether a `go.work` leaves out the module at `root`.
fn leaves_out(work: &Path, text: &str, root: &Path) -> bool {
    let real = |p: &Path| krate_diag::paths::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let root = real(root);
    let dir = work.parent().unwrap_or(work);
    // A path may have spaces, so it is not read as words.
    let mut block = false;
    let uses = text.lines().filter_map(|line| {
        let line = line.split("//").next().unwrap_or_default().trim();
        if block {
            block = line != ")";
            return (block && !line.is_empty()).then_some(line);
        }
        let of = line.strip_prefix("use")?;
        let used = of.trim();
        if used == "(" {
            block = true;
            return None;
        }
        (used.len() < of.len()).then_some(used)
    });
    let quotes = ['"', '`'];
    !uses
        .map(|u| real(&dir.join(u.trim_matches(quotes))))
        .any(|used| used == root)
}

/// The toolchain that the go command picks for a module when that is not the
/// installed one. A version of the language has no patch.
fn selected(go_mod: &str, installed: &str, setting: &str) -> Option<String> {
    let local = Version::read(installed)?;
    let bare = |v: &str| v.strip_prefix("go").unwrap_or(v).to_owned();
    let least = match setting.trim() {
        "" | "auto" => None,
        "local" => return None,
        path if path == "path" || path.starts_with("path+") => return None,
        other => match other.strip_suffix("+auto") {
            Some(least) => Some(bare(least)),
            None => {
                // A name is used whatever the module asks for.
                let same = Version::read(other)?.cmp(&local) == Ordering::Equal;
                return (!same).then(|| bare(other));
            }
        },
    };
    let all = directives(go_mod);
    let asked = all.iter().filter_map(|d| match d[..] {
        ["go" | "toolchain", version] => Some(bare(version)),
        _ => None,
    });
    let known = least
        .into_iter()
        .chain(asked)
        .filter_map(|v| Some((Version::read(&v)?, v)));
    let (version, name) = known.max_by_key(|(version, _)| *version)?;
    (version > local).then_some(name)
}

/// Where the module cache has a downloaded toolchain.
fn toolchain_dir(cache: &Path, version: &str, os: &str, arch: &str) -> PathBuf {
    cache
        .join("golang.org")
        .join(format!("toolchain@v0.0.1-go{version}.{os}-{arch}"))
}

/// Where the module cache has a module: capital letters are written as `!` and
/// the small letter.
fn module_dir(cache: &Path, module: &str, version: &str) -> PathBuf {
    let mut escaped = String::new();
    for c in module.chars() {
        if c.is_uppercase() {
            escaped.push('!');
        }
        escaped.extend(c.to_lowercase());
    }
    krate_diag::paths::native(cache.join(format!("{escaped}@{version}")))
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE", default)]
struct GoEnv {
    goversion: String,
    gomodcache: PathBuf,
    goenv: String,
    gohostos: String,
    gohostarch: String,
    gowork: String,
    goflags: String,
}

/// The go command for a project.
#[derive(Debug, Clone)]
pub struct Go {
    pub(super) root: PathBuf,
    program: PathBuf,
    /// The names of this machine's system and processor, as Go has them.
    pub os: String,
    pub arch: String,
    /// The toolchain that runs in the project, as `go1.26.1`.
    pub version: String,
    /// A workspace above the project does not have it.
    outside: bool,
    /// Shows what the commands print.
    pub verbose: bool,
}

/// The error for something that needs Go on a machine without it.
pub fn need_go(why: &str) -> Diagnostic {
    let message = format!("the go command was not found on PATH: {why}");
    let hint = format!(
        "install Go ({INSTALL}), then open a new terminal so it is on PATH; or remove the Go host code from the app"
    );
    Diagnostic::new("go.mod", 1, 1, message, hint, "").with_code(NEED_GO)
}

impl Go {
    /// Finds Go and what the module needs of it. What it has to download first
    /// can take minutes, so that happens here, where it is told.
    pub fn find(root: &Path, verbose: bool) -> Result<Self, Box<Diagnostic>> {
        let program = step::program("go").ok_or_else(|| {
            Box::new(need_go(
                "the app has Go host code, which is compiled with the Go toolchain",
            ))
        })?;
        Self::at(program, root, verbose)
    }

    /// [`Go::find`] with a go command that is known.
    pub fn at(program: PathBuf, root: &Path, verbose: bool) -> Result<Self, Box<Diagnostic>> {
        let mut go = Self {
            root: root.to_owned(),
            program,
            os: String::new(),
            arch: String::new(),
            version: String::new(),
            outside: false,
            verbose,
        };
        // The installed Go answers, so this downloads nothing.
        let mut ask = Command::new(&go.program);
        ask.args([
            "env",
            "-json",
            "GOVERSION",
            "GOMODCACHE",
            "GOENV",
            "GOHOSTOS",
            "GOHOSTARCH",
            "GOWORK",
            "GOFLAGS",
        ]);
        ask.current_dir(root).env("PWD", root);
        ask.env("GOTOOLCHAIN", "local");
        let line = step::line_of(&ask);
        let out = step::run(&Step::quiet(), &mut ask, None, false);
        let out =
            out.map_err(|e| Box::new(failed("cannot run the go command", &line, &e.to_string())))?;
        let env: GoEnv = match serde_json::from_slice(&out.stdout) {
            Ok(env) if out.ok => env,
            _ => return Err(Box::new(failed("go env failed", &line, &out.text))),
        };
        let work = Path::new(&env.gowork);
        go.outside = std::fs::read_to_string(work).is_ok_and(|t| leaves_out(work, &t, root));
        go.version = env.goversion.split(' ').next().unwrap_or_default().into();
        (go.os, go.arch) = (env.gohostos.clone(), env.gohostarch.clone());
        let go_mod = std::fs::read_to_string(root.join("go.mod")).unwrap_or_default();
        go.get_toolchain(&go_mod, &env)?;
        go.get_modules(&go_mod, &env)?;
        Ok(go)
    }

    /// A go command in the project, which builds for this machine.
    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        // Without PWD Go resolves the links in the path of the directory, and
        // then names other paths than the ones it was given.
        c.current_dir(&self.root).env("PWD", &self.root);
        c.env("GOOS", &self.os).env("GOARCH", &self.arch);
        if self.outside {
            c.env("GOWORK", "off");
        }
        c
    }

    fn get_toolchain(&mut self, go_mod: &str, env: &GoEnv) -> Result<(), Box<Diagnostic>> {
        let setting = std::env::var("GOTOOLCHAIN").ok();
        let setting = setting.filter(|s| !s.is_empty()).unwrap_or_else(|| {
            let file = std::fs::read_to_string(&env.goenv).unwrap_or_default();
            let mut of_file = file.lines().filter_map(|l| l.strip_prefix("GOTOOLCHAIN="));
            of_file.next_back().unwrap_or_default().trim().to_owned()
        });
        let wanted = selected(go_mod, &env.goversion, &setting);
        if let Some(version) = &wanted
            && !toolchain_dir(&env.gomodcache, version, &self.os, &self.arch).is_dir()
        {
            let step = Step {
                label: "Go toolchain",
                note: &format!("Downloading Go {version} (first run only)"),
                doing: &format!("downloading Go {version}"),
                ..Step::default()
            };
            let mut run = self.command();
            run.args(["list", "-m"]);
            let line = step::line_of(&run);
            let failure = |out: &str| {
                let what = format!("downloading the Go {version} toolchain failed");
                let mut d = failed(&what, &line, out);
                d.hint = format!(
                    "go.mod asks for Go {version}; check the network and GOPROXY, or install Go {version} or newer from {INSTALL}"
                );
                d
            };
            match step::run(&step, &mut run, None, self.verbose) {
                Ok(out) if out.ok => {}
                Ok(out) => return Err(Box::new(failure(&out.text))),
                Err(e) => return Err(Box::new(failure(&e.to_string()))),
            }
        }
        if wanted.is_some() || setting.starts_with("path") {
            let mut ask = self.command();
            ask.args(["env", "GOVERSION"]);
            if let Ok(out) = step::run(&Step::quiet(), &mut ask, None, false)
                && out.ok
            {
                let text = String::from_utf8_lossy(&out.stdout);
                self.version = text.split_whitespace().next().unwrap_or_default().into();
            }
        }
        Ok(())
    }

    fn get_modules(&self, go_mod: &str, env: &GoEnv) -> Result<(), Box<Diagnostic>> {
        let (Some(version), false) = required(go_mod, NATIVE_MODULE) else {
            return Ok(());
        };
        let vendored = self.root.join("vendor/modules.txt").exists();
        let there = module_dir(&env.gomodcache, NATIVE_MODULE, version).is_dir();
        if there || vendored || env.goflags.contains("-mod=vendor") {
            return Ok(());
        }
        let step = Step {
            label: "Go modules",
            note: "Downloading the app's Go dependencies (first run only)",
            doing: "downloading Go modules",
            unit: "modules",
            counted: Some(|line| line.strip_prefix("go: downloading ")),
            ..Step::default()
        };
        let mut run = self.command();
        run.args(["mod", "download"]);
        let line = step::line_of(&run);
        let text = match step::run(&step, &mut run, None, self.verbose) {
            Ok(out) if out.ok => return Ok(()),
            Ok(out) => out.text,
            Err(e) => e.to_string(),
        };
        let mut d = failed("downloading the app's Go modules failed", &line, &text);
        d.hint = "check the network and GOPROXY (or GOFLAGS=-mod=mod and GONOSUMDB for private modules), then run go mod download in the project".into();
        Err(Box::new(d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolchain_a_module_asks_for() {
        let cases = [
            ("go 1.25", "go1.26.1", "", None),
            ("go 1.26.1", "go1.26.1", "", None),
            ("go 1.26.1", "go1.24.3", "", Some("1.26.1")),
            (
                "go 1.24\ntoolchain go1.26.1",
                "go1.25.0",
                "",
                Some("1.26.1"),
            ),
            (
                "go 1.26.1\ntoolchain go1.24.0",
                "go1.25.0",
                "",
                Some("1.26.1"),
            ),
            ("go 1.24\ntoolchain go1.25.0", "go1.25.2", "", None),
            ("go 1.27", "go1.26.1", "", Some("1.27")),
            ("go 1.26", "go1.26.1", "", None),
            ("go 1.26.0", "go1.26rc1", "", Some("1.26.0")),
            ("go 1.26.1", "go1.24.3", "local", None),
            ("go 1.26.1", "go1.24.3", "path", None),
            ("go 1.20", "go1.24.3", "go1.26.1", Some("1.26.1")),
            ("go 1.20", "go1.26.1", "go1.26.1", None),
            ("go 1.20", "go1.24.3", "go1.26.1+auto", Some("1.26.1")),
            ("go 1.20", "go1.27.0", "go1.26.1+auto", None),
            ("go 1.99", "devel go1.99-abc Mon", "", None),
            ("go 1.26.1", "go1.26.1 X:nocoverageredesign", "", None),
            ("", "go1.24.3", "", None),
            ("go 1.24 // go 1.30", "go1.24.3", "", None),
        ];
        for (lines, installed, setting, want) in cases {
            let go_mod = format!("module a\n\n{lines}\n");
            let got = selected(&go_mod, installed, setting);
            assert_eq!(got.as_deref(), want, "{lines} {installed} {setting}");
        }
    }

    #[test]
    fn versions_in_the_order_of_go() {
        let order = [
            "1.9",
            "1.10",
            "1.21",
            "1.21alpha1",
            "1.21beta1",
            "1.21rc1",
            "1.21.0",
            "go1.21.1",
        ];
        let read: Vec<Version> = order.iter().filter_map(|v| Version::read(v)).collect();
        assert_eq!(read.len(), order.len());
        assert!(read.is_sorted_by(|a, b| a < b), "{read:?}");
        assert_eq!(Version::read("go1.26.1"), Version::read("1.26.1"));
        assert_eq!(Version::read("devel"), None);
    }

    #[test]
    fn what_a_module_requires() {
        let go_mod = "module a\n\nrequire (\n\tgithub.com/x/y v1.2.3\n\tgithub.com/p/q v0.1.0 // indirect\n)\n\nreplace github.com/p/q => ../q\nrequire github.com/s/t v1.0.0\n";
        assert_eq!(required(go_mod, "github.com/x/y"), (Some("v1.2.3"), false));
        assert_eq!(required(go_mod, "github.com/p/q"), (Some("v0.1.0"), true));
        assert_eq!(required(go_mod, "github.com/s/t"), (Some("v1.0.0"), false));
        assert_eq!(required(go_mod, "a"), (None, false));
        let block = "module a\nreplace (\n\ta/b => ../b\n)\n";
        assert_eq!(required(block, "a/b"), (None, true));
    }

    #[test]
    fn places_in_the_module_cache() {
        let dir = toolchain_dir(Path::new("mc"), "1.26.1", "windows", "amd64");
        assert!(dir.ends_with("golang.org/toolchain@v0.0.1-go1.26.1.windows-amd64"));
        let dir = module_dir(Path::new("mc"), "github.com/Azure/x", "v1.0.0");
        assert!(dir.ends_with("github.com/!azure/x@v1.0.0"));
    }

    #[test]
    fn workspaces_with_and_without_the_app() {
        let dir = tempfile::tempdir().expect("a directory");
        let app = dir.path().join("my app");
        std::fs::create_dir_all(&app).expect("created");
        let work = dir.path().join("go.work");
        let without = |text: &str| leaves_out(&work, text, &app);
        assert!(without("go 1.26\n\nuse ./other\n"));
        assert!(without("go 1.26\n\nuse (\n\t./other // ./my app\n)\n"));
        assert!(!without("go 1.26\nuse (\n\t./other\n\t\"./my app\"\n)\n"));
        assert!(!without("use `./my app`\n"));
        assert!(!without(&format!("use {:?}\n", app.display())) || cfg!(windows));
    }
}
