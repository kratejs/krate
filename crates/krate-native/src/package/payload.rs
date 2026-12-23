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

fn input(at: &Path, message: String, hint: &str) -> Vec<krate_diag::Diagnostic> {
    problem(INPUT, &at.to_string_lossy(), message, hint)
}

impl Payload {
    pub fn find(out: &Path, os: &str, arch: &str) -> Result<Self> {
        if arch == UNIVERSAL {
            let (arm, intel) = (Self::find(out, os, "arm64")?, Self::find(out, os, "amd64")?);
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
            return Self::of_release(data, &archive, beside).map_err(|e| input(&program, e, ""));
        }
        let json = beside.get(&format!("app/{MANIFEST_FILE}"));
        let app = json
            .and_then(|e| e.read().ok())
            .and_then(|json| serde_json::from_slice(&json).ok());
        let app = app.ok_or_else(|| {
            let message = "the executable has no app in it, and there is no app/app.json beside it";
            input(&program, message.into(), "run krate native build first")
        })?;
        Ok(Self {
            program: data,
            beside,
            app,
        })
    }

    /// Takes the Go host out of the file of a release.
    fn of_release(
        mut program: Vec<u8>,
        archive: &Archive,
        mut beside: Tree,
    ) -> Result<Self, String> {
        let shown = |e: std::io::Error| e.to_string();
        let json = archive.read(MANIFEST_FILE).map_err(shown)?;
        let mut app: Manifest = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
        if let Some(go) = app.go_host.as_mut().filter(|go| archive.has(&go.binary)) {
            let inside = std::mem::take(&mut go.binary);
            let name = inside.rsplit('/').next().unwrap_or(&inside);
            go.binary = format!("{HOST}/{name}");
            go.sha256.clear();
            beside.program(&go.binary, archive.read(&inside).map_err(shown)?);
            let mut pack = Packer::default();
            let json = serde_json::to_string_pretty(&app).map_err(|e| e.to_string())? + "\n";
            pack.add(MANIFEST_FILE, json.as_bytes()).map_err(shown)?;
            for name in archive.names() {
                if name != inside && name != MANIFEST_FILE {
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

    /// Makes one app of those for the two processors of Macs: every program gets
    /// both, and everything else has to be the same.
    fn merge(self, intel: &Self) -> Result<Self> {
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
        let (arm, other) = (self.beside.all(), intel.beside.all());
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
