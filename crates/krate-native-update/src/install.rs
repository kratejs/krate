//! Replacing the installed files, and bringing them back.
//!
//! Everything is prepared next to the installed files and then renamed, so
//! that nothing is copied while the app is in pieces. The replaced files stay
//! until the new version has shown that it starts.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::archive::{is_plain_name, set_mode};
use crate::{Error, Result, safe_name};

const PREVIOUS: &str = ".krate-prev";
const FAILED: &str = ".krate-failed";
/// Of versions that kept nothing.
const OLD: &str = ".krate-old";
const NEW: &str = ".krate-new-";

/// Renames a file or directory. Tests have one that fails.
pub(crate) type Rename<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// What an update replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// The entries of the directory of the program.
    Tree { dir: PathBuf, program: String },
    /// An `.app` directory of macOS.
    Bundle(PathBuf),
    /// One file, such as an AppImage.
    File(PathBuf),
}

/// The files an update replaced, as `state.json` has them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Previous {
    pub kind: String,
    pub target: PathBuf,
    /// The program that ran.
    pub exe: PathBuf,
    /// Has the replaced files, or is the replaced bundle or file.
    pub dir: PathBuf,
    /// The entries of a tree that came with the update.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub placed: Vec<String>,
    /// Those that were replaced.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trashed: Vec<String>,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// A hidden neighbour of a bundle.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(suffix);
    path.with_file_name(name)
}

fn remove(path: &Path) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn bundle_of(program: &Path) -> Option<&Path> {
    let mut parents = program.ancestors();
    parents.find(|p| p.extension() == Some(OsStr::new("app")))
}

impl Place {
    /// The place of a program, which may be in an AppImage.
    pub fn of(program: &Path, app_image: Option<&Path>, os: &str) -> Result<Self> {
        if os == "macos" {
            let bundle = bundle_of(program).ok_or_else(|| {
                Error::failed(format!(
                    "{} is not in an .app bundle, which an update replaces as a whole",
                    program.display()
                ))
            })?;
            return Ok(Self::Bundle(bundle.to_owned()));
        }
        if let Some(image) = app_image.filter(|_| os == "linux") {
            return Ok(Self::File(image.to_owned()));
        }
        let name = program.file_name().and_then(OsStr::to_str);
        match (program.parent(), name) {
            (Some(dir), Some(name)) => Ok(Self::Tree {
                dir: dir.to_owned(),
                program: name.to_owned(),
            }),
            _ => Err(Error::failed(format!(
                "{} has no directory",
                program.display()
            ))),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Tree { .. } => "tree",
            Self::Bundle(_) => "bundle",
            Self::File(_) => "file",
        }
    }

    pub(crate) fn target(&self) -> &Path {
        match self {
            Self::Tree { dir, .. } => dir,
            Self::Bundle(path) | Self::File(path) => path,
        }
    }

    /// Where the new files are prepared, on the same disk.
    pub(crate) fn stage(&self, version: &str) -> PathBuf {
        let version = safe_name(version);
        match self {
            Self::Tree { dir, .. } => dir.join(format!("{NEW}{version}")),
            Self::Bundle(path) => beside(path, &format!(".new-{version}")),
            Self::File(path) => with_suffix(path, &format!(".new-{version}")),
        }
    }

    fn previous_dir(&self) -> PathBuf {
        match self {
            Self::Tree { dir, .. } => dir.join(PREVIOUS),
            Self::Bundle(path) => beside(path, ".prev"),
            Self::File(path) => with_suffix(path, ".prev"),
        }
    }

    fn previous(&self, program: &Path) -> Previous {
        Previous {
            kind: self.kind().into(),
            target: self.target().to_owned(),
            exe: program.to_owned(),
            dir: self.previous_dir(),
            ..Previous::default()
        }
    }

    /// Whether what a file says about replaced files is about this place. The
    /// file is in the data directory, where pages of the app may write.
    pub(crate) fn is_of(&self, p: &Previous) -> bool {
        let names = p.placed.iter().chain(&p.trashed);
        p.kind == self.kind()
            && p.target == self.target()
            && p.dir == self.previous_dir()
            && names.clone().all(|n| is_plain_name(n) && !is_own(n))
    }

    /// What to start again. The program of an AppImage is only there while it
    /// runs.
    pub fn start<'a>(&'a self, program: &'a Path) -> &'a Path {
        match self {
            Self::File(image) => image,
            _ => program,
        }
    }

    /// Replaces the installed files with those of an unpacked update. When
    /// something fails, everything is as it was.
    pub(crate) fn install(&self, stage: &Path, program: &Path, rename: Rename) -> Result<Previous> {
        let mut previous = self.previous(program);
        match self {
            Self::Tree { dir, program } => {
                install_tree(stage, dir, program, rename, &mut previous)?;
            }
            Self::Bundle(bundle) => {
                let next = find_bundle(stage, bundle.file_name())?;
                swap(&next, bundle, &previous.dir, rename)?;
            }
            Self::File(file) => {
                let next = only_file(stage)?;
                if let Ok(old) = fs::metadata(file) {
                    keep_mode(&next, &old).map_err(Error::at(next.display()))?;
                }
                swap(&next, file, &previous.dir, rename)?;
            }
        }
        Ok(previous)
    }

    /// Puts the replaced files back and removes those of the update.
    pub(crate) fn restore(&self, p: &Previous, rename: Rename) -> Result<()> {
        let at = |path: &Path| Error::at(format!("bringing {} back", path.display()));
        let Self::Tree { dir, .. } = self else {
            let target = self.target();
            let failed = with_suffix(target, ".failed");
            remove(&failed).map_err(at(target))?;
            if !exists(&p.dir) {
                return Err(Error::failed("the files of the version before are gone"));
            }
            rename(target, &failed).map_err(at(target))?;
            if let Err(e) = rename(&p.dir, target) {
                let _ = rename(&failed, target);
                return Err(at(target)(e));
            }
            let _ = remove(&failed);
            return Ok(());
        };
        let failed = dir.join(FAILED);
        let mut first = fs::create_dir_all(&failed).map_err(at(&failed));
        for name in p.placed.iter().rev() {
            let path = dir.join(name);
            if exists(&path) {
                let moved = rename(&path, &failed.join(name)).map_err(at(&path));
                first = first.and(moved);
            }
        }
        for name in &p.trashed {
            let moved = rename(&p.dir.join(name), &dir.join(name)).map_err(at(&dir.join(name)));
            first = first.and(moved);
        }
        if first.is_ok() {
            // The program that runs right now stays on Windows, until the
            // next start.
            let _ = remove(&failed);
            let _ = remove(&p.dir);
        }
        first
    }

    /// Removes what earlier updates left next to the program. Only when no
    /// update waits to show that it starts.
    pub(crate) fn clean_up(&self) {
        let _ = remove(&self.previous_dir());
        match self {
            Self::Tree { dir, .. } => {
                for name in [OLD, FAILED] {
                    let _ = remove(&dir.join(name));
                }
                for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                    if entry.file_name().to_string_lossy().starts_with(NEW) {
                        let _ = remove(&entry.path());
                    }
                }
            }
            Self::Bundle(path) => {
                let _ = remove(&beside(path, ".old"));
                let _ = remove(&with_suffix(path, ".failed"));
            }
            Self::File(path) => {
                let _ = remove(&with_suffix(path, ".failed"));
            }
        }
    }
}

impl Previous {
    /// Removes the replaced files, which nobody needs any more.
    pub(crate) fn discard(&self) {
        let _ = remove(&self.dir);
    }
}

fn is_own(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with(".krate-")
}

#[cfg(unix)]
fn keep_mode(next: &Path, old: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    set_mode(next, old.permissions().mode() | 0o500)
}

#[cfg(not(unix))]
fn keep_mode(next: &Path, _: &fs::Metadata) -> io::Result<()> {
    set_mode(next, 0o755)
}

fn names(dir: &Path) -> Result<Vec<String>> {
    let read = || -> io::Result<Vec<OsString>> {
        fs::read_dir(dir)?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    };
    let mut names = Vec::new();
    for name in read().map_err(Error::at(dir.display()))? {
        let name = name.into_string();
        names.push(name.map_err(|_| Error::failed("a file of the update has no valid name"))?);
    }
    names.sort_unstable();
    Ok(names)
}

/// The directory with the entries to install, and their names. An archive may
/// have them in one directory that has the name of the version.
pub(crate) fn unwrap_tree(stage: &Path, program: &str) -> Result<(PathBuf, Vec<String>)> {
    let top = names(stage)?;
    if let [only] = &*top {
        let inner = stage.join(only);
        if only != "app" && inner.is_dir() && inner.join(program).exists() {
            let names = names(&inner)?;
            return Ok((inner, names));
        }
    }
    Ok((stage.to_owned(), top))
}

fn install_tree(
    stage: &Path,
    dir: &Path,
    program: &str,
    rename: Rename,
    previous: &mut Previous,
) -> Result<()> {
    let (stage, names) = unwrap_tree(stage, program)?;
    if !names.iter().any(|n| n == program) {
        return Err(Error::failed(format!("the update does not have {program}")));
    }
    if let Some(name) = names.iter().find(|n| is_own(n)) {
        return Err(Error::failed(format!("the update must not have {name}")));
    }
    let kept = previous.dir.clone();
    remove(&kept)
        .and_then(|()| fs::create_dir_all(&kept))
        .map_err(|e| {
            Error::failed(format!(
                "{} is not writable: {e} (an app from a package manager is updated by it)",
                dir.display()
            ))
        })?;
    for name in &names {
        let to = dir.join(name);
        let mut step = Ok(());
        if exists(&to) {
            step = rename(&to, &kept.join(name));
            if step.is_ok() {
                previous.trashed.push(name.clone());
            }
        }
        if step.is_ok() {
            step = rename(&stage.join(name), &to);
        }
        match step {
            Ok(()) => previous.placed.push(name.clone()),
            Err(e) => {
                let undone = undo_tree(dir, previous, rename);
                let undone = undone.map_or_else(|e| format!("; {e}"), |()| String::new());
                return Err(Error::failed(format!("installing {name}: {e}{undone}")));
            }
        }
    }
    Ok(())
}

/// Takes back what an update did to the directory so far.
fn undo_tree(dir: &Path, p: &Previous, rename: Rename) -> Result<()> {
    let mut first = Ok(());
    for name in p.placed.iter().rev() {
        first = first.and(remove(&dir.join(name)));
    }
    for name in p.trashed.iter().rev() {
        first = first.and(rename(&p.dir.join(name), &dir.join(name)));
    }
    first.and_then(|()| remove(&p.dir)).map_err(Error::at(
        "the files before are in part still in .krate-prev",
    ))
}

/// Puts `next` in the place of `target`, which goes to `kept`.
fn swap(next: &Path, target: &Path, kept: &Path, rename: Rename) -> Result<()> {
    let name = target.display();
    let aside = remove(kept).and_then(|()| rename(target, kept));
    aside.map_err(|e| {
        Error::failed(format!(
            "moving {name} aside: {e} (is its directory writable?)"
        ))
    })?;
    rename(next, target).map_err(|e| {
        let back = rename(kept, target);
        let back = back.map_or_else(
            |e| format!("; it is still in {}: {e}", kept.display()),
            |()| String::new(),
        );
        Error::failed(format!("installing {name}: {e}{back}"))
    })
}

/// The bundle in an unpacked update: the one with this name, or the only one.
pub(crate) fn find_bundle(stage: &Path, name: Option<&OsStr>) -> Result<PathBuf> {
    if let Some(same) = name.map(|n| stage.join(n)).filter(|p| p.is_dir()) {
        return Ok(same);
    }
    let names = names(stage)?;
    let mut bundles = names
        .iter()
        .map(|n| stage.join(n))
        .filter(|p| p.is_dir() && p.extension() == Some(OsStr::new("app")));
    match (bundles.next(), bundles.next()) {
        (Some(only), None) => Ok(only),
        (None, _) => Err(Error::failed("the update has no .app bundle")),
        _ => Err(Error::failed("the update has more than one .app bundle")),
    }
}

/// The file in the directory where the update of a single file is prepared.
fn only_file(stage: &Path) -> Result<PathBuf> {
    match &*names(stage)? {
        [only] if !stage.join(only).is_dir() => Ok(stage.join(only)),
        _ => Err(Error::failed("an update of one file must have just that")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_has_a_place() {
        let of = |program: &str, image: Option<&str>, os| {
            Place::of(Path::new(program), image.map(Path::new), os)
        };
        let bundle = of("/Applications/A.app/Contents/MacOS/a", None, "macos");
        assert_eq!(bundle, Ok(Place::Bundle("/Applications/A.app".into())));
        of("/usr/local/bin/a", None, "macos").expect_err("no bundle");
        let image = of("/tmp/.mount/a", Some("/home/a.AppImage"), "linux").expect("a file");
        assert_eq!(
            image.start(Path::new("/tmp/.mount/a")),
            Path::new("/home/a.AppImage")
        );
        let tree = of("/opt/a/run", None, "linux").expect("a directory");
        assert_eq!(
            tree.stage("1.0.0+x y"),
            Path::new("/opt/a/.krate-new-1.0.0_x_y")
        );
    }

    /// Whatever step fails, the app is as it was.
    #[test]
    fn an_install_that_fails_is_taken_back() {
        let write = |path: PathBuf, body: &str| {
            fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            fs::write(path, body).expect("written");
        };
        let read = |path: PathBuf| fs::read_to_string(path).expect("a file");
        for kind in ["tree", "bundle"] {
            let mut fails_at = 0;
            loop {
                let temp = tempfile::tempdir().expect("temp dir");
                let app = temp.path().join("A.app");
                let stage = temp.path().join("stage");
                let new = if kind == "tree" {
                    stage.clone()
                } else {
                    stage.join("A.app")
                };
                for (dir, body) in [(&app, "old"), (&new, "new")] {
                    write(dir.join("run"), body);
                    write(dir.join("app/app.json"), body);
                }
                write(new.join("more"), "new");
                let os = if kind == "tree" { "linux" } else { "macos" };
                let program = app.join("run");
                let place = Place::of(&program, None, os).expect("a place");
                assert_eq!(place.kind(), kind);
                let steps = std::cell::Cell::new(0);
                let failing = |from: &Path, to: &Path| {
                    steps.set(steps.get() + 1);
                    if steps.get() == fails_at + 1 {
                        return Err(io::Error::other("no more"));
                    }
                    rename(from, to)
                };
                let done = place.install(&stage, &program, &failing);
                if done.is_ok() {
                    // It has gone past the last step.
                    assert_eq!(read(program), "new");
                    break;
                }
                assert_eq!(read(app.join("run")), "old", "{kind} {fails_at}");
                assert_eq!(read(app.join("app/app.json")), "old", "{kind} {fails_at}");
                assert_eq!(names(&app).expect("a directory"), ["app", "run"]);
                fails_at += 1;
            }
            assert_eq!(fails_at, if kind == "tree" { 5 } else { 2 });
        }
    }

    #[test]
    fn only_records_about_this_place_count() {
        let place = Place::of(Path::new("/opt/a/run"), None, "linux").expect("a place");
        let good = Previous {
            placed: vec!["run".into()],
            trashed: vec!["run".into(), "app".into()],
            ..place.previous(Path::new("/opt/a/run"))
        };
        assert!(place.is_of(&good));
        for bad in [
            Previous {
                target: "/home/user".into(),
                ..good.clone()
            },
            Previous {
                dir: "/home/user/x".into(),
                ..good.clone()
            },
            Previous {
                kind: "file".into(),
                ..good.clone()
            },
            Previous {
                placed: vec!["../b".into()],
                ..good.clone()
            },
            Previous {
                trashed: vec![".krate-prev".into()],
                ..good.clone()
            },
        ] {
            assert!(!place.is_of(&bad), "{bad:?}");
        }
    }
}
