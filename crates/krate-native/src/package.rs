//! `krate native package`: what people install, made of what a release built.
//!
//! Nearly all formats are written here, so that every system can package for the
//! others. Where only a tool can make one, it is asked for, or left out with a
//! note when there is another format with the same app.
//!
//! A release has its Go host inside its one file and unpacks it when it starts
//! first. An installed app has a directory of its own, so [`Payload`] puts that
//! program beside the app: nothing is written at a start, and a signature can
//! cover it.

mod deb;
pub mod icons;
pub mod linux;
mod macos;
mod md5;
pub mod meta;
mod msix;
mod payload;
mod rpm;
mod sandbox;
pub mod tree;
mod windows;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;

use self::icons::Icon;
use self::meta::{Meta, icon_error};
pub use self::payload::Payload;
use crate::app::Target;
use crate::step;

type Result<T, E = Vec<Diagnostic>> = std::result::Result<T, E>;

/// An app for both processors of Macs.
pub const UNIVERSAL: &str = "universal";
const INPUT: &str = "KR7220";
const NO_TOOL: &str = "KR7221";
const FORMAT: &str = "KR7222";
const WRITE: &str = "KR7228";

/// An error of packaging, with the setting or the file it is about.
fn problem(
    code: &'static str,
    at: &str,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> Vec<Diagnostic> {
    vec![Diagnostic::new(at, 1, 1, message, hint, "").with_code(code)]
}

fn wrote(path: &Path, e: &std::io::Error) -> Vec<Diagnostic> {
    let hint = "check that the output directory is writable";
    problem(WRITE, &path.to_string_lossy(), e.to_string(), hint)
}

/// A file or a bundle that was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub path: PathBuf,
    pub format: &'static str,
    /// The updater downloads this one.
    pub update: bool,
    /// For people.
    pub detail: &'static str,
}

impl Artifact {
    fn new(path: &Path, format: &'static str) -> Self {
        Self {
            path: path.into(),
            format,
            update: false,
            detail: "",
        }
    }

    fn detail(mut self, detail: &'static str) -> Self {
        self.detail = detail;
        self
    }

    fn update(mut self) -> Self {
        self.update = true;
        self
    }
}

/// What to package.
#[derive(Debug, Clone, Default)]
pub struct Package {
    /// The directory of a build, whose directory `packages` gets the result.
    pub out: PathBuf,
    pub os: String,
    /// `amd64`, `arm64` or [`UNIVERSAL`].
    pub arch: String,
    /// In place of those of the config.
    pub formats: Vec<String>,
    /// Where the packages will be hosted.
    pub base_url: String,
    /// Where tools are looked for, or `PATH`.
    pub tools: Option<OsString>,
}

pub struct Packaged {
    pub artifacts: Vec<Artifact>,
    pub notes: Vec<String>,
}

/// The formats of each system. The first is always made, as what the updater
/// downloads; `app` is what the others for macOS are made of.
fn formats_of(os: &str) -> &'static [&'static str] {
    match os {
        "darwin" => &["zip", "app", "dmg", "pkg"],
        "windows" => &["zip", "nsis", "msix"],
        _ => &["tar.gz", "deb", "rpm", "appimage", "flatpak", "snap"],
    }
}

impl Package {
    /// The formats besides the first.
    fn wanted(&self, native: &NativeConfig) -> Result<BTreeSet<String>> {
        let valid = formats_of(&self.os);
        let mut wanted = BTreeSet::new();
        for f in &self.formats {
            let f = match &*f.trim().to_lowercase() {
                "tgz" => "tar.gz".to_owned(),
                f => f.to_owned(),
            };
            if !valid.contains(&&*f) {
                let message = format!("format {f:?} is not available for {}", self.os);
                let hint = format!("formats for {}: {}", self.os, valid.join(", "));
                return Err(problem(FORMAT, "--format", message, hint));
            }
            wanted.insert(f);
        }
        if !wanted.is_empty() {
            return Ok(wanted);
        }
        let bundle = &native.bundle;
        match &*self.os {
            "darwin" => {
                wanted.insert("dmg".into());
            }
            "windows" if bundle.windows.installer.is_empty() => {}
            "windows" => {
                wanted.insert(bundle.windows.installer.clone());
            }
            _ if bundle.linux.formats.is_empty() => {
                wanted.insert("deb".into());
            }
            _ => wanted.extend(bundle.linux.formats.iter().cloned()),
        }
        Ok(wanted)
    }

    pub fn run(&self, root: &Path, native: &NativeConfig) -> Result<Packaged> {
        let wanted = self.wanted(native)?;
        let payload = Payload::find(&self.out, &self.os, &self.arch)?;
        let meta = Meta::read(root, native, payload.app.clone())?;
        let icon = Icon::read(meta.icon.as_deref(), &meta.app_id).map_err(|why| {
            icon_error(
                meta.icon.as_deref().unwrap_or(Path::new("native.icons")),
                why,
            )
        })?;
        let out = self.out.join("packages");
        std::fs::create_dir_all(&out).map_err(|e| wrote(&out, &e))?;
        let mut making = Making {
            meta: &meta,
            icon: &icon,
            root: root.to_owned(),
            out,
            os: self.os.clone(),
            arch: self.arch.clone(),
            base_url: self.base_url.clone(),
            wanted,
            tools: self.tools.clone(),
            done: Packaged {
                artifacts: Vec::new(),
                notes: Vec::new(),
            },
        };
        if icon.generated {
            making.note("native.icons is not set; using a generated placeholder icon");
        } else if icon.small {
            making.note("the icon is smaller than 512 pixels; large icon sizes will look soft (use 1024x1024)");
        }
        match &*self.os {
            "darwin" => macos::package(&mut making, &payload)?,
            "windows" => windows::package(&mut making, &payload)?,
            _ => linux::package(&mut making, &payload)?,
        }
        making.done.artifacts.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(making.done)
    }
}

/// A target of `--target`, with the one for both processors of Macs.
pub fn target(text: &str) -> Option<(String, String)> {
    if matches!(text, "darwin/universal" | "macos/universal") {
        return Some(("darwin".into(), UNIVERSAL.into()));
    }
    Target::parse(text).map(|t| (t.os, t.arch))
}

/// The packages while they are made.
struct Making<'m> {
    meta: &'m Meta,
    icon: &'m Icon,
    root: PathBuf,
    out: PathBuf,
    os: String,
    arch: String,
    base_url: String,
    wanted: BTreeSet<String>,
    tools: Option<OsString>,
    done: Packaged,
}

impl Making<'_> {
    fn wants(&self, format: &str) -> bool {
        self.wanted.contains(format)
    }

    fn made(&mut self, artifact: Artifact) {
        self.done.artifacts.push(artifact);
    }

    fn note(&mut self, note: impl Into<String>) {
        self.done.notes.push(note.into());
    }

    /// `<slug>-<version>-<os>-<arch>` with an ending, in the output.
    fn named(&self, ending: &str) -> PathBuf {
        let (slug, version) = (self.meta.slug(), &self.meta.version.text);
        let name = format!("{slug}-{version}-{}-{}{ending}", self.os, self.arch);
        self.out.join(name)
    }

    /// The empty directory for the files of the app as they are installed.
    fn stage(&self) -> Result<PathBuf> {
        let dir = self.out.join(format!("{}-{}", self.os, self.arch));
        let empty = || {
            match std::fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            std::fs::create_dir_all(&dir)
        };
        empty().map_err(|e| wrote(&dir, &e))?;
        Ok(dir)
    }

    fn tool(&self, name: &str) -> Option<Command> {
        let found = match &self.tools {
            Some(path) => step::program_in(name, path),
            None => step::program(name),
        };
        found.map(Command::new)
    }

    /// A tool that a format cannot do without.
    fn need(&self, name: &str, format: &str, hint: &str) -> Result<Command> {
        self.tool(name).ok_or_else(|| {
            let message =
                format!("{name} is needed for the {format} format and was not found in PATH");
            problem(NO_TOOL, &format!("--format {format}"), message, hint)
        })
    }

    /// Runs a tool. The error is what it wrote.
    fn run(&self, command: &mut Command) -> Result<(), String> {
        krate_diag::outln!("  $ {}", step::line_of(command));
        let done = command
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        if done.status.success() {
            return Ok(());
        }
        let said = [&*done.stdout, &*done.stderr].concat();
        Err(format!(
            "{}\n{}",
            String::from_utf8_lossy(&said).trim(),
            done.status
        ))
    }
}
