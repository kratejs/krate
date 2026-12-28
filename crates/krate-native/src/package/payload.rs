//! What a build made, as the files that packages install.

use std::path::{Path, PathBuf};

use krate_native_embed::exe::{self, machine};
use krate_native_embed::{Archive, Packer};
use krate_native_proto::manifest::{MANIFEST_FILE, Manifest};

use super::tree::{Entry, Tree};
use super::{INPUT, Result, UNIVERSAL, problem};
use crate::release::report::Report;

const DIFFER: &str = "KR7300";
/// Where the Go host is in an installed app.
const HOST: &str = "host";

pub struct Payload {
    pub program: Vec<u8>,
    /// The files that stay in the directory of the program.
    pub beside: Tree,
    /// The manifest of the app as it was built.
    pub app: Manifest,
}

/// The files of an app as they are installed.
pub struct Staged {
    /// The bundle, or the directory with the program.
    pub dir: PathBuf,
    pub app: Manifest,
}

/// Takes the updater out of an app, and says whether it had one.
fn for_store(app: &mut Manifest) -> bool {
    let before = app.permissions.len();
    app.permissions.retain(|p| p != "updater");
    app.updater.take().is_some() || app.permissions.len() != before
}

/// The manifest of the app that a program carries or has beside it.
fn manifest_of(program: &Path) -> Result<Manifest> {
    let bad = |e: String| input(program, e, "run krate native build first");
    let archive = Archive::of_program(program).map_err(|e| bad(e.to_string()))?;
    let json = match archive {
        Some(archive) => archive.read(MANIFEST_FILE),
        None => {
            let dir = program.parent().unwrap_or(program);
            let mac = dir
                .with_file_name("Resources")
                .join("app")
                .join(MANIFEST_FILE);
            std::fs::read(dir.join("app").join(MANIFEST_FILE)).or_else(|_| std::fs::read(mac))
        }
    };
    let json = json.map_err(|e| bad(e.to_string()))?;
    serde_json::from_slice(&json).map_err(|e| bad(e.to_string()))
}

fn input(at: &Path, message: String, hint: &str) -> Vec<krate_diag::Diagnostic> {
    problem(INPUT, &at.to_string_lossy(), message, hint)
}

impl Payload {
    /// The app of a build. `store` leaves out what a store does not allow: an
    /// updater.
    pub fn find(out: &Path, os: &str, arch: &str, store: bool) -> Result<Self> {
        if arch == UNIVERSAL {
            let one = |arch| Self::find(out, os, arch, store);
            let (arm, intel) = (one("arm64")?, one("amd64")?);
            return arm.merge(&intel);
        }
        let program = program(out, os, arch)?;
        if let Ok(m) = machine(&program)
            && (m.os != os || (m.arch != arch && m.arch != UNIVERSAL))
        {
            let message = format!(
                "the executable is built for {}/{}, not {os}/{arch}",
                m.os, m.arch
            );
            let hint = format!("rebuild it with --target {os}/{arch}");
            return Err(input(&program, message, &hint));
        }
        let bad = |e: std::io::Error| input(&program, e.to_string(), "");
        let mut beside = Tree::default();
        let dir = program.parent().unwrap_or(out);
        for entry in std::fs::read_dir(dir).map_err(bad)?.flatten() {
            if entry.path() != program {
                let name = entry.file_name().to_string_lossy().into_owned();
                beside.disk(&name, &entry.path()).map_err(bad)?;
            }
        }
        let data = std::fs::read(&program).map_err(bad)?;
        if let Some(archive) = Archive::of_program(&program).map_err(bad)? {
            return Self::of_release(data, &archive, beside, store)
                .map_err(|e| input(&program, e, ""));
        }
        let name = format!("app/{MANIFEST_FILE}");
        let json = beside.get(&name);
        let app = json
            .and_then(|e| e.read().ok())
            .and_then(|json| serde_json::from_slice(&json).ok());
        let mut app: Manifest = app.ok_or_else(|| {
            let message = "the executable has no app in it, and there is no app/app.json beside it";
            input(&program, message.into(), "run krate native build first")
        })?;
        if store && for_store(&mut app) {
            let json = serde_json::to_string_pretty(&app).unwrap_or_default() + "\n";
            beside.data(&name, json);
        }
        Ok(Self {
            program: data,
            beside,
            app,
        })
    }

    /// Takes the Go and Rust hosts out of the file of a release.
    fn of_release(
        mut program: Vec<u8>,
        archive: &Archive,
        mut beside: Tree,
        store: bool,
    ) -> Result<Self, String> {
        let shown = |e: std::io::Error| e.to_string();
        let json = archive.read(MANIFEST_FILE).map_err(shown)?;
        let mut app: Manifest = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
        let mut changed = store && for_store(&mut app);
        let mut out = Vec::new();
        let hosts = app.go_host.iter_mut().chain(&mut app.rust_host);
        for host in hosts.filter(|h| archive.has(&h.binary)) {
            let inside = std::mem::take(&mut host.binary);
            let name = inside.rsplit('/').next().unwrap_or(&inside);
            host.binary = format!("{HOST}/{name}");
            host.sha256.clear();
            beside.program(&host.binary, archive.read(&inside).map_err(shown)?);
            out.push(inside);
            changed = true;
        }
        let logic = crate::logic::beside(archive, &mut beside).map_err(shown)?;
        if changed || !logic.is_empty() {
            let mut pack = Packer::default();
            let json = serde_json::to_string_pretty(&app).map_err(|e| e.to_string())? + "\n";
            pack.add(MANIFEST_FILE, json.as_bytes()).map_err(shown)?;
            for name in archive.names() {
                let kept = !out.iter().any(|o| o == name) && !logic.contains(name);
                if name != MANIFEST_FILE && kept {
                    let data = archive.read(name).map_err(shown)?;
                    pack.add(name, &data).map_err(shown)?;
                }
            }
            let packed = pack.finish().map_err(shown)?;
            exe::detach(&mut program)?;
            exe::attach(&mut program, &packed, &app.app_id)?;
        }
        Ok(Self {
            program,
            beside,
            app,
        })
    }

    /// The manifest of an app that was built, or else the one in `dir`.
    pub fn manifest(out: &Path, os: &str, arch: &str, dir: &Path) -> Result<Manifest> {
        let built = program(out, os, arch).and_then(|p| manifest_of(&p));
        built.or_else(|e| {
            let json = std::fs::read(dir.join(MANIFEST_FILE)).ok();
            json.and_then(|j| serde_json::from_slice(&j).ok()).ok_or(e)
        })
    }

    /// The app that an earlier run packaged.
    pub fn staged(stage: &Path, os: &str, to: &str) -> Result<Staged> {
        let nothing = || {
            let message = format!("nothing to {to}: there is no app in {}", stage.display());
            input(stage, message, "run krate native package first")
        };
        let inside = |dir: &Path| {
            let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
            all.map(|e| e.path())
                .filter(|p| {
                    !p.file_name()
                        .is_some_and(|n| n.as_encoded_bytes().starts_with(b"."))
                })
                .collect::<Vec<_>>()
        };
        let mac = os == "darwin";
        let mut dirs = inside(stage).into_iter().filter(|p| p.is_dir());
        let dir = dirs.find(|p| !mac || p.extension().is_some_and(|e| e == "app"));
        let dir = dir.ok_or_else(nothing)?;
        let programs = if mac {
            dir.join("Contents/MacOS")
        } else {
            dir.clone()
        };
        let ending = if mac { "" } else { "exe" };
        let found = inside(&programs).into_iter().filter(|p| {
            p.is_file()
                && (mac
                    || p.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case(ending)))
        });
        let app = found.into_iter().find_map(|p| manifest_of(&p).ok());
        let app = app.ok_or_else(nothing)?;
        Ok(Staged { dir, app })
    }

    /// Makes one app of those for the two processors of Macs: every program gets
    /// both, and everything else has to be the same.
    fn merge(mut self, intel: &Self) -> Result<Self> {
        let mut other_side = intel.beside.clone();
        crate::logic::only_of_both(&mut self.beside, &mut other_side);
        let differ = |at: &str, message: String| {
            let hint = "build both architectures from the same sources";
            problem(DIFFER, at, message, hint)
        };
        let join = |at: &str, a: &[u8], b: &[u8]| {
            if a == b {
                return Ok(a.to_vec());
            }
            exe::join(&[a, b]).map_err(|e| differ(at, e))
        };
        let mut beside = Tree::default();
        let (arm, other) = (self.beside.all(), other_side.all());
        for (names, there, side) in [(&arm, &other, "amd64"), (&other, &arm, "arm64")] {
            if let Some(name) = names.keys().find(|n| !there.contains_key(*n)) {
                return Err(differ(
                    name,
                    format!("the {side} build does not have this file"),
                ));
            }
        }
        for (name, entry) in arm {
            let read = |e: &Entry| e.read().map_err(|e| differ(name, e.to_string()));
            match entry {
                Entry::Data(_, program) | Entry::File(_, program) => {
                    let data = join(name, &read(entry)?, &read(other[name])?)?;
                    beside.put(name, Entry::Data(data, *program));
                }
                entry => beside.put(name, entry.clone()),
            }
        }
        Ok(Self {
            program: join("the app", &self.program, &intel.program)?,
            beside,
            app: self.app,
        })
    }
}

/// The program that a build made for a target: the report names it, and without
/// one it is the only program in the directory of the target.
fn program(out: &Path, os: &str, arch: &str) -> Result<PathBuf> {
    let target = format!("{os}/{arch}");
    let report = Report::read(out);
    let listed = report.and_then(|r| {
        let found = r.targets.into_iter().find(|t| t.target == target)?;
        let path = out.join(found.binary);
        let inside = !path.components().any(|c| c.as_os_str() == "..");
        (inside && path.is_file()).then_some(path)
    });
    if let Some(path) = listed {
        return Ok(path);
    }
    let dir = out.join(format!("{os}-{arch}"));
    let files = std::fs::read_dir(&dir).into_iter().flatten().flatten();
    let mut programs = files
        .map(|e| e.path())
        .filter(|p| p.is_file() && machine(p).is_ok());
    if let (Some(path), None) = (programs.next(), programs.next()) {
        return Ok(path);
    }
    let message = format!(
        "nothing to package for {target}: no program in {}",
        dir.display()
    );
    let hint = format!("build first: krate native build --release --target {target}");
    Err(input(out, message, &hint))
}
