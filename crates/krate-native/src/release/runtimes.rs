//! Host children in a release: the bundle and its JavaScript runtime in one
//! program, so that people need nothing installed.
//!
//! Node has its single executable applications, Bun and Deno compile for every
//! system by themselves, and scriptc makes a program without an engine.

use std::path::{Path, PathBuf};
use std::process::Command;

use krate_bundler::{BundleRequest, Bundler, EntryPoint, Platform, ScriptForm, ScriptOptions};
use krate_diag::Diagnostic;

use crate::app::{Target, shell};
use crate::host::CHILD_BANNER;
use crate::runtime::deno_flags_of_a_program;
use crate::step::{self, Step, program};

const UNAVAILABLE: &str = "KR7233";
const FAILED: &str = "KR7234";
const NO_TOOLCHAIN: &str = "KR7236";
/// What Node looks for to know that a program has a script.
const FUSE: &str = "NODE_SEA_FUSE_fce680ab2cc467b6e072b8b5df1996b2";
/// How much of the output of a tool an error shows.
const SHOWN: usize = 1500;

/// One host child to compile.
pub struct Child<'c> {
    /// `node`, `bun`, `deno` or `scriptc`.
    pub runtime: &'c str,
    /// A module that imports nothing but the modules of Node.
    pub bundle: &'c Path,
    /// `native.host.version`.
    pub version: &'c str,
    pub permissions: &'c [String],
    pub verbose: bool,
}

type Result<T> = std::result::Result<T, Vec<Diagnostic>>;

fn problem(code: &'static str, message: String, hint: String) -> Vec<Diagnostic> {
    vec![Diagnostic::new("krate.config", 1, 1, message, hint, "").with_code(code)]
}

/// Whether a version is the wanted one, or one of its line: 22 has 22.4.1.
pub(crate) fn is_version(wanted: &str, found: &str) -> bool {
    let wanted = wanted.trim().trim_start_matches('v');
    let rest = found.strip_prefix(wanted);
    wanted.is_empty() || rest.is_some_and(|r| r.is_empty() || r.starts_with('.'))
}

/// The first number of a version in what a program printed.
fn version_in(text: &str) -> Option<&str> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.');
    Some(rest[..end.unwrap_or(rest.len())].trim_end_matches('.'))
}

impl Child<'_> {
    /// Its file name, without the ending of Windows.
    pub fn name(&self) -> String {
        format!("krate-host-{}", self.runtime)
    }

    fn unavailable(&self, message: &str, hint: String) -> Vec<Diagnostic> {
        let message = format!("native.host.runtime {}: {message}", self.runtime);
        problem(UNAVAILABLE, message, hint)
    }

    /// The error for a config that leaves the runtime to the machine of others.
    pub fn not_bundled(&self) -> Vec<Diagnostic> {
        let message = "a release build must bundle the runtime, but native.host.bundle is false";
        let hint = "set native.host.bundle to true (the default); a runtime found on PATH is only for development";
        self.unavailable(message, hint.into())
    }

    /// The runtime that compiles: a variable names it, or else it is on PATH.
    fn tool(&self) -> Result<PathBuf> {
        let name = self.runtime;
        let var = format!("KRATE_{}", name.to_uppercase());
        let given = std::env::var_os(&var).filter(|v| !v.is_empty());
        let found = given.map(PathBuf::from).or_else(|| program(name));
        let tool = found.ok_or_else(|| {
            let hint = format!("install {name} or set {var} to its executable");
            self.unavailable(&format!("{name} was not found on PATH"), hint)
        })?;
        if self.version.is_empty() {
            return Ok(tool);
        }
        let shown = tool.display();
        let out = Command::new(&tool).arg("--version").output();
        let out = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        let Some(found) = out.as_deref().ok().and_then(version_in) else {
            let hint = format!("check that the file is a {name} executable");
            return Err(self.unavailable(&format!("{shown} --version names no version"), hint));
        };
        if !is_version(self.version, found) {
            let message = format!(
                "{shown} is version {found}, but native.host.version is {:?}",
                self.version
            );
            let hint = format!(
                "install the pinned version, point {var} at it, or change native.host.version"
            );
            return Err(self.unavailable(&message, hint));
        }
        Ok(tool)
    }

    fn run(&self, what: &str, command: &mut Command) -> Result<()> {
        let line = step::line_of(command);
        let label = format!("Compiling the {} host: {what}", self.runtime);
        let step = Step {
            label: &label,
            doing: &label,
            lazy: true,
            ..Step::default()
        };
        let text = match step::run(&step, command, None, self.verbose) {
            Ok(done) if done.ok => return Ok(()),
            Ok(done) => format!("{}{}", String::from_utf8_lossy(&done.stdout), done.text),
            Err(e) => e.to_string(),
        };
        let text = text.trim();
        let start = text.len().saturating_sub(SHOWN);
        let start = (start..text.len()).find(|i| text.is_char_boundary(*i));
        let text = text[start.unwrap_or(0)..].replace('\n', "\n    ");
        let hint = "run the command by hand to see the full output; see docs/native/runtimes";
        Err(problem(
            FAILED,
            format!("{what} failed:\n    $ {line}\n    {text}"),
            hint.into(),
        ))
    }

    /// Makes the program for a system in a directory and gives its path.
    pub fn compile(&self, bundler: &dyn Bundler, target: &Target, dir: &Path) -> Result<PathBuf> {
        let to = dir.join(target.program(&self.name()));
        std::fs::create_dir_all(dir)
            .and_then(|()| match std::fs::remove_file(&to) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            })
            .map_err(|e| crate::app::io_error("writing the host programs", &e))?;
        match self.runtime {
            "node" => self.node(bundler, target, &to)?,
            "bun" => {
                let mut c = Command::new(self.tool()?);
                c.args(["build", "--compile"]);
                c.arg(format!("--target={}", bun_target(target)));
                c.arg("--outfile").arg(&to).arg(self.bundle);
                self.run("bun build --compile", &mut c)?;
            }
            "deno" => {
                let mut c = Command::new(self.tool()?);
                c.args(["compile", "--target", &deno_target(target), "--output"]);
                c.arg(&to);
                c.args(deno_flags_of_a_program(self.permissions, target));
                c.arg(self.bundle);
                self.run("deno compile", &mut c)?;
            }
            _ => self.scriptc(target, &to)?,
        }
        shell::executable(&to)
            .map_err(|e| crate::app::io_error("writing the host programs", &e))?;
        Ok(to)
    }

    /// The Node program that becomes the host. This machine's own, or for
    /// another system the one that a variable names.
    fn node_for(&self, target: &Target, own: &Path) -> Result<PathBuf> {
        if *target == Target::default() {
            return Ok(own.to_owned());
        }
        let (os, arch) = (&target.os, &target.arch);
        let var = format!("KRATE_NODE_{}_{}", os.to_uppercase(), arch.to_uppercase());
        let given = std::env::var_os(&var).filter(|v| !v.is_empty());
        given.map(PathBuf::from).ok_or_else(|| {
            let message = format!(
                "building the node executable for {os}/{arch} needs that platform's node binary"
            );
            let more = if os == "darwin" {
                " (a universal macOS app needs one for each architecture; Bun and Deno compile for both by themselves)"
            } else {
                ""
            };
            let hint = format!(
                "download it from nodejs.org and set {var} to the path of its node executable{more}"
            );
            self.unavailable(&message, hint)
        })
    }

    fn node(&self, bundler: &dyn Bundler, target: &Target, to: &Path) -> Result<()> {
        let node = self.tool()?;
        let base = self.node_for(target, &node)?;
        let io = |e: std::io::Error| crate::app::io_error("writing the node program", &e);
        let work = tempfile::Builder::new()
            .prefix(".sea-")
            .tempdir_in(to.parent().unwrap_or(Path::new(".")))
            .map_err(io)?;
        let script = common_js(bundler, self.bundle)?;
        std::fs::write(work.path().join("main.cjs"), script).map_err(io)?;
        let config = r#"{"main":"main.cjs","output":"sea.blob","disableExperimentalSEAWarning":true,"useCodeCache":false,"useSnapshot":false}"#;
        std::fs::write(work.path().join("sea-config.json"), config).map_err(io)?;
        let mut c = Command::new(&node);
        c.current_dir(work.path());
        c.args(["--experimental-sea-config", "sea-config.json"]);
        self.run("node --experimental-sea-config", &mut c)?;

        std::fs::copy(&base, to).map_err(io)?;
        shell::executable(to).map_err(io)?;
        let mac = target.os == "darwin";
        let codesign = |args: &[&str]| {
            let mut c = Command::new("codesign");
            c.args(args).arg(to);
            c
        };
        let here = mac && cfg!(target_os = "macos");
        if here {
            // It may have none.
            let _ = codesign(&["--remove-signature"]).output();
        }
        let mut c = match program("postject") {
            Some(tool) => Command::new(tool),
            None => {
                let npx = program("npx").ok_or_else(|| {
                    let hint = "install postject (npm install -g postject), or npm, whose npx downloads it";
                    self.unavailable("postject was not found on PATH", hint.into())
                })?;
                let mut c = Command::new(npx);
                c.args(["--yes", "postject"]);
                c
            }
        };
        // Relative names: a .cmd file of Windows takes few characters as they are.
        c.current_dir(work.path());
        c.arg(Path::new("..").join(to.file_name().unwrap_or_default()));
        c.args(["NODE_SEA_BLOB", "sea.blob", "--sentinel-fuse", FUSE]);
        if mac {
            c.args(["--macho-segment-name", "NODE_SEA"]);
        }
        self.run("injecting the script with postject", &mut c)?;
        if here {
            self.run("codesign", &mut codesign(&["--sign", "-"]))?;
        }
        Ok(())
    }

    fn scriptc(&self, target: &Target, to: &Path) -> Result<()> {
        let missing = |message: String, hint: String| {
            let message = format!("native.host.runtime scriptc: {message}");
            problem(NO_TOOLCHAIN, message, hint)
        };
        let tool = program("scriptc").ok_or_else(|| {
            let hint = "install it with npm install -g scriptc (needs Node 24 or later)";
            missing("scriptc was not found on PATH".into(), hint.into())
        })?;
        let here = *target == Target::default();
        let linker = if here && target.os != "windows" {
            "clang"
        } else {
            "zig"
        };
        let given = std::env::var_os("SCRIPTC_LINKER").is_some_and(|v| !v.is_empty());
        if !given && program(linker).is_none() {
            let (os, arch) = (&target.os, &target.arch);
            let message = format!(
                "{linker} was not found on PATH; scriptc links {os}/{arch} executables with it"
            );
            return Err(missing(
                message,
                format!("install {linker}, or set SCRIPTC_LINKER"),
            ));
        }
        let mut c = Command::new(tool);
        c.arg("build").arg(self.bundle).arg("-o").arg(to);
        c.args(["--strip", "--optimization", "release"]);
        if !here {
            let triple = match (&*target.os, &*target.arch) {
                ("linux", "arm64") => "aarch64-linux-gnu",
                ("linux", _) => "x86_64-linux-gnu",
                ("windows", "amd64") => "x86_64-windows-gnu",
                (os, arch) => {
                    let hint = "build macOS executables on a Mac; Linux and Windows x64 need zig and the runtime pack of the target";
                    let message = format!("scriptc cannot build for {os}/{arch} from here");
                    return Err(self.unavailable(&message, hint.into()));
                }
            };
            c.env("SCRIPTC_TARGET", triple);
        }
        self.run("scriptc build", &mut c)
    }
}

/// The bundle as a script that is not a module, which is all that a Node
/// program in one file can have.
fn common_js(bundler: &dyn Bundler, bundle: &Path) -> Result<Vec<u8>> {
    let text = std::fs::read_to_string(bundle);
    let text = text.map_err(|e| crate::app::io_error("reading the host bundle", &e))?;
    // A script has its own `require`.
    let text = text.replacen(CHILD_BANNER, "", 1);
    let id = bundle.to_string_lossy().into_owned();
    let mut request = BundleRequest::new(Platform::Node, bundle.parent().unwrap_or(bundle));
    request.entries = vec![EntryPoint {
        name: "main".into(),
        module: id.clone(),
    }];
    request.virtual_modules.insert(id, text);
    request.external = vec!["node:*".into()];
    request.minify = false;
    request.single_file = true;
    request.entry_names = "[name].cjs".into();
    request.script = Some(ScriptOptions {
        form: ScriptForm::CommonJs,
        target: "es2022".into(),
        ..ScriptOptions::default()
    });
    let out = bundler.bundle(&request)?;
    let file = out.file("main.cjs");
    file.map(|f| f.contents.clone()).ok_or_else(|| {
        problem(
            FAILED,
            "the host bundle became no script".into(),
            String::new(),
        )
    })
}

fn bun_target(t: &Target) -> String {
    let arch = if t.arch == "arm64" { "arm64" } else { "x64" };
    format!("bun-{}-{arch}", t.os)
}

fn deno_target(t: &Target) -> String {
    let arch = if t.arch == "arm64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let system = match &*t.os {
        "darwin" => "apple-darwin",
        "windows" => "pc-windows-msvc",
        _ => "unknown-linux-gnu",
    };
    format!("{arch}-{system}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(version_in("deno 2.1.4 (stable)\nv8 13"), Some("2.1.4"));
        assert_eq!(version_in("v22.4.1\n"), Some("22.4.1"));
        assert_eq!(version_in("no"), None);
        assert!(is_version("", "1.2.3") && is_version("v22", "22.4.1") && is_version("1.2", "1.2"));
        assert!(!is_version("2", "22.4.1") && !is_version("22.4.1", "22.4"));
    }

    #[test]
    fn targets_of_the_compilers() {
        let t = |s| Target::parse(s).expect("a target");
        assert_eq!(bun_target(&t("windows/amd64")), "bun-windows-x64");
        assert_eq!(deno_target(&t("darwin/arm64")), "aarch64-apple-darwin");
        assert_eq!(deno_target(&t("linux/amd64")), "x86_64-unknown-linux-gnu");
    }
}
