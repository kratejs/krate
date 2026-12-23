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
pub(crate) mod macos;
mod md5;
pub mod meta;
mod msix;
mod payload;
mod rpm;
mod sandbox;
pub mod sign;
mod store;
pub mod tree;
pub mod update;
mod windows;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native_proto::manifest::Manifest;

use self::icons::Icon;
use self::meta::{Meta, icon_error};
pub use self::payload::Payload;
use self::sign::Keys;
use self::update::Release;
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
    /// Signs what is made.
    pub sign: bool,
    /// Has Apple look at the app before it goes into an archive.
    pub notarize: bool,
    pub keys: Keys,
    pub release: Release,
}

#[derive(Debug, Default)]
pub struct Packaged {
    pub artifacts: Vec<Artifact>,
    pub notes: Vec<String>,
}

impl Packaged {
    fn add(&mut self, other: Self) {
        self.artifacts.extend(other.artifacts);
        let new = other.notes.into_iter();
        let new: Vec<_> = new.filter(|n| !self.notes.contains(n)).collect();
        self.notes.extend(new);
    }
}

/// The formats of each system. The first is always made, as what the updater
/// downloads; `app` is what the others for macOS are made of.
fn formats_of(os: &str) -> &'static [&'static str] {
    match os {
        "darwin" => &["zip", "app", "dmg", "pkg", "mas"],
        "windows" => &["zip", "nsis", "msix", "msix-store"],
        _ => &["tar.gz", "deb", "rpm", "appimage", "flatpak", "snap"],
    }
}

impl Package {
    /// The formats besides the first.
    fn wanted(&self, native: &NativeConfig) -> Result<BTreeSet<String>> {
        if self.os == "windows" && self.arch == UNIVERSAL {
            let store = "msix-store";
            if self.formats.iter().any(|f| f != store) {
                let message = "windows/universal is the bundle for the Microsoft Store";
                let hint = "use --format msix-store, or name one processor";
                return Err(problem(FORMAT, "--format", message, hint));
            }
            return Ok([store.to_owned()].into());
        }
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

    /// Packages what a build made.
    pub fn run(&self, root: &Path, native: &NativeConfig) -> Result<Packaged> {
        if self.notarize && !(self.sign && self.os == "darwin") {
            let message = "--notarize is for macOS and needs --sign with a Developer ID identity";
            return Err(problem(FORMAT, "--notarize", message, "add --sign"));
        }
        let wanted = self.wanted(native)?;
        let stores = ["mas", "msix-store"];
        let (store, wanted): (BTreeSet<_>, BTreeSet<_>) =
            wanted.into_iter().partition(|w| stores.contains(&&**w));
        if self.notarize && !store.is_empty() {
            let message = "--notarize does not apply to the Mac App Store";
            let hint = "leave it out: Apple reviews the app after the upload";
            return Err(problem(FORMAT, "--notarize", message, hint));
        }
        let mut done = Packaged::default();
        if !wanted.is_empty() || store.is_empty() {
            let payload = Payload::find(&self.out, &self.os, &self.arch, false)?;
            let app = payload.app.clone();
            done.add(
                self.make(root, native, app, wanted, |making| match &*self.os {
                    "darwin" => macos::package(making, &payload),
                    "windows" => windows::package(making, &payload),
                    _ => linux::package(making, &payload),
                })?,
            );
        }
        if !store.is_empty() {
            done.add(self.store(root, native)?);
        }
        Ok(done)
    }

    /// The variant for the store of the system.
    fn store(&self, root: &Path, native: &NativeConfig) -> Result<Packaged> {
        if self.os == "darwin" {
            let payload = Payload::find(&self.out, &self.os, &self.arch, true)?;
            let app = payload.app.clone();
            return self.make(root, native, app, BTreeSet::new(), |making| {
                store::mac(making, &payload)
            });
        }
        let one = |arch: &str| Payload::find(&self.out, &self.os, arch, true);
        if self.arch != UNIVERSAL {
            let payload = one(&self.arch)?;
            let app = payload.app.clone();
            return self.make(root, native, app, BTreeSet::new(), |making| {
                let files = windows::files(making, &payload)?;
                let package = store::windows(making, &files)?;
                store::windows_upload(making, &package)
            });
        }
        let both = [
            ("x64", "amd64", one("amd64")?),
            ("arm64", "arm64", one("arm64")?),
        ];
        let app = both[0].2.app.clone();
        self.make(root, native, app, BTreeSet::new(), |making| {
            let mut packages = Vec::new();
            for (name, arch, payload) in &both {
                let files = windows::files(making, payload)?;
                making.arch = (*arch).into();
                packages.push((*name, store::windows(making, &files)?));
            }
            making.arch = UNIVERSAL.into();
            store::windows_bundle(making, &packages)
        })
    }

    /// The directory for the files of the app as they are installed.
    fn staged(&self) -> PathBuf {
        let name = format!("{}-{}", self.os, self.arch);
        self.out.join("packages").join(name)
    }

    /// Signs what an earlier run packaged, and makes its archives and installers
    /// again.
    pub fn sign(&self, root: &Path, native: &NativeConfig) -> Result<Packaged> {
        if self.os == "linux" {
            let dir = self.out.join("app");
            let app = Payload::manifest(&self.out, &self.os, &self.arch, &dir)?;
            return self.make(root, native, app, BTreeSet::new(), |making| {
                making.sign_packages()
            });
        }
        let wanted = self.wanted(native)?;
        if let Some(store) = wanted.iter().find(|w| *w == "mas" || *w == "msix-store") {
            let message = format!("{store} is signed while it is packaged, or by the store");
            let hint = "run krate native package for it, on a Mac with --identity and --installer-identity";
            return Err(problem(FORMAT, "--format", message, hint));
        }
        let staged = Payload::staged(&self.staged(), &self.os, "sign")?;
        self.make(root, native, staged.app.clone(), wanted, |making| {
            making.sign = true;
            if self.os == "darwin" {
                making.sign_app(&staged.dir)?;
                macos::archives(making, &staged.dir, None)
            } else {
                windows::packages(making, &staged.dir)
            }
        })
    }

    /// Has Apple look at the signed app of an earlier run, and makes its
    /// archives again with the answer in it.
    pub fn notarize(&self, root: &Path, native: &NativeConfig) -> Result<Packaged> {
        if self.os != "darwin" {
            let message = format!("notarization is for macOS apps, and not for {}", self.os);
            let hint = "use --target darwin/arm64, darwin/amd64 or darwin/universal";
            return Err(problem(FORMAT, "--target", message, hint));
        }
        let mut wanted = self.wanted(native)?;
        wanted.remove("mas");
        let staged = Payload::staged(&self.staged(), &self.os, "notarize")?;
        self.make(root, native, staged.app.clone(), wanted, |making| {
            making.notarize(&staged.dir)?;
            // A new image needs its signature again.
            making.sign = making.has_identity();
            macos::archives(making, &staged.dir, None)
        })
    }

    fn make(
        &self,
        root: &Path,
        native: &NativeConfig,
        app: Manifest,
        wanted: BTreeSet<String>,
        with: impl FnOnce(&mut Making<'_>) -> Result<()>,
    ) -> Result<Packaged> {
        let meta = Meta::read(root, native, app)?;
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
            sign: self.sign,
            notarize: self.notarize,
            keys: &self.keys,
            release: &self.release,
            done: Packaged::default(),
        };
        if icon.generated {
            making.note("native.icons is not set; using a generated placeholder icon");
        } else if icon.small {
            making.note("the icon is smaller than 512 pixels; large icon sizes will look soft (use 1024x1024)");
        }
        with(&mut making)?;
        making.updates()?;
        making.done.artifacts.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(making.done)
    }
}

/// A target of `--target` with those for both processors, and whether it is the
/// Mac App Store.
pub fn target(text: &str) -> Option<(String, String, bool)> {
    let (os, arch) = text.split_once('/').unwrap_or((text, ""));
    let store = os == "mas";
    let os = match os {
        "mas" | "macos" => "darwin",
        os => os,
    };
    if arch == UNIVERSAL && (os == "darwin" || os == "windows") {
        return Some((os.into(), UNIVERSAL.into(), store));
    }
    if text == "mas" {
        return Some((os.into(), Target::default().arch, true));
    }
    Target::parse(&format!("{os}/{arch}")).map(|t| (t.os, t.arch, store))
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
    sign: bool,
    notarize: bool,
    keys: &'m Keys,
    release: &'m Release,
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
    fn stage(&self, variant: &str) -> Result<PathBuf> {
        let dir = self.out.join(format!("{variant}-{}", self.arch));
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

    /// Runs a tool and returns what it wrote, which is also the error.
    fn run(&self, command: &mut Command) -> Result<String, String> {
        krate_diag::outln!("  $ {}", sign::shown(command));
        let done = command
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        let said = [&*done.stdout, &*done.stderr].concat();
        let said = String::from_utf8_lossy(&said).trim().to_owned();
        if done.status.success() {
            Ok(said)
        } else {
            Err(format!("{said}\n{}", done.status))
        }
    }
}
