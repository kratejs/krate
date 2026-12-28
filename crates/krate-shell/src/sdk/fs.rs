//! Files inside the app's own directories and what the user handed over.
//!
//! A path is resolved through links before it is compared with the allowed
//! roots. A local program that swaps a link between the check and the use can
//! still win that race; it runs as the user and could touch the files itself.

use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use krate_diag::paths::canonicalize;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Date, Payload};
use serde::Serialize;

use super::dirs::{AppDirs, ensure_private};
use super::{Args, blocking, encode};
use crate::registry::Registration;

/// The largest file a page can read in one piece.
const MAX_READ: u64 = 64 << 20;

pub struct Scope {
    /// Always allowed. A relative path starts at the first.
    roots: Vec<PathBuf>,
    /// Files and directories the user picked, dropped or opened.
    grants: RwLock<Vec<PathBuf>>,
}

fn io_error(e: &io::Error) -> HostError {
    let code = match e.kind() {
        ErrorKind::NotFound => "not_found",
        ErrorKind::AlreadyExists => "already_exists",
        ErrorKind::PermissionDenied => "access_denied",
        _ => "internal",
    };
    HostError::new(code, e.to_string())
}

/// What is wrong with a file that could not be opened. Windows says that access
/// to a directory is denied.
fn open_error(path: &str, real: &Path, e: &io::Error) -> HostError {
    if real.is_dir() {
        return HostError::new("is_directory", format!("fs: {path:?} is a directory"));
    }
    io_error(e)
}

fn denied(path: &str) -> HostError {
    HostError::new(
        "permission_denied",
        format!("fs: {path:?} is outside the folders this app may access"),
    )
    .with_data(serde_json::json!({
        "permission": "fs", "reason": "outside_scope", "path": path,
    }))
}

/// Resolves `.` and `..` in the text of a path.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            part => out.push(part),
        }
    }
    out
}

/// Resolves the links in a path. The end of it may not exist yet, so that a
/// new file can be checked before it is created.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let path = clean(path);
    let mut existing = path.as_path();
    loop {
        match canonicalize(existing) {
            Ok(real) => {
                let rest = path.strip_prefix(existing).unwrap_or(Path::new(""));
                // Joining an empty path would add a separator.
                return Ok(if rest.as_os_str().is_empty() {
                    real
                } else {
                    real.join(rest)
                });
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            Err(e) => {
                // A link to something that does not exist: writing to it
                // would create its target, wherever that is.
                if existing.symlink_metadata().is_ok() {
                    return Err(io::Error::new(
                        ErrorKind::PermissionDenied,
                        format!("{} is a link to nothing", existing.display()),
                    ));
                }
                existing = existing.parent().ok_or(e)?;
            }
        }
    }
}

/// [`resolve`] for removing and moving: a link at the end stays a link.
fn resolve_entry(path: &Path) -> io::Result<PathBuf> {
    let path = clean(path);
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => Ok(resolve(dir)?.join(name)),
        _ => resolve(&path),
    }
}

/// Windows file names ignore case.
fn same(a: &Path, b: &Path) -> bool {
    a == b
        || (cfg!(windows)
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
}

fn is_inside(root: &Path, path: &Path) -> bool {
    let mut path = path.components();
    root.components().all(|part| {
        path.next()
            .is_some_and(|p| same(p.as_ref() as &Path, part.as_ref() as &Path))
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    name: String,
    is_dir: bool,
    size: u64,
    mod_time: Date,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileInfo {
    name: String,
    size: u64,
    is_dir: bool,
    mod_time: Date,
    mode: u32,
}

fn modified(m: &std::fs::Metadata) -> Date {
    m.modified().map_or(Date(0), Date::from)
}

fn permissions(m: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777;
    #[cfg(not(unix))]
    return if m.permissions().readonly() {
        0o444
    } else {
        0o666
    };
}

impl Scope {
    /// The scope of an app: its own directories.
    pub fn of_app(dirs: &AppDirs) -> io::Result<Self> {
        for dir in dirs.all() {
            ensure_private(dir)?;
        }
        Self::new(dirs.all().map(PathBuf::as_path))
    }

    pub fn new<'a>(roots: impl IntoIterator<Item = &'a Path>) -> io::Result<Self> {
        Ok(Self {
            roots: roots.into_iter().map(resolve).collect::<io::Result<_>>()?,
            grants: RwLock::default(),
        })
    }

    /// Allows a file, or a directory with all that is in it. A link grants
    /// what it points at.
    pub fn grant(&self, path: &Path) -> io::Result<()> {
        let real = resolve(&std::path::absolute(path)?)?;
        if !real.exists() && !real.parent().is_some_and(Path::is_dir) {
            return Err(io::Error::new(
                ErrorKind::NotFound,
                format!("neither {} nor its directory exists", path.display()),
            ));
        }
        let mut grants = self.grants.write().unwrap_or_else(PoisonError::into_inner);
        if !grants.contains(&real) {
            grants.push(real);
        }
        Ok(())
    }

    fn is_root(&self, real: &Path) -> bool {
        let grants = self.grants.read().unwrap_or_else(PoisonError::into_inner);
        self.roots
            .iter()
            .chain(grants.iter())
            .any(|r| same(r, real))
    }

    fn allows(&self, real: &Path) -> bool {
        let grants = self.grants.read().unwrap_or_else(PoisonError::into_inner);
        self.roots
            .iter()
            .chain(grants.iter())
            // A granted file covers only itself.
            .any(|r| same(r, real) || (is_inside(r, real) && r.is_dir()))
    }

    fn check_with(
        &self,
        path: &str,
        resolve: fn(&Path) -> io::Result<PathBuf>,
    ) -> HostResult<PathBuf> {
        if path.is_empty() || path.contains('\0') {
            return Err(HostError::bad_args("fs: invalid path"));
        }
        let base = self
            .roots
            .first()
            .ok_or_else(|| HostError::bad_args("fs: the app has no data directory"))?;
        let real = match resolve(&base.join(path)) {
            Ok(real) => real,
            // What is wrong outside the scope is nobody's business.
            Err(e) if !self.allows(&clean(&base.join(path))) => {
                let _ = e;
                return Err(denied(path));
            }
            Err(e) if e.kind() == ErrorKind::PermissionDenied => return Err(denied(path)),
            Err(e) => return Err(io_error(&e)),
        };
        if self.allows(&real) {
            Ok(real)
        } else {
            Err(denied(path))
        }
    }

    /// The real path behind `path`, when the app may use it.
    pub fn check(&self, path: &str) -> HostResult<PathBuf> {
        self.check_with(path, resolve)
    }

    pub fn read(&self, path: &str) -> HostResult<Vec<u8>> {
        let real = self.check(path)?;
        let file = std::fs::File::open(&real).map_err(|e| open_error(path, &real, &e))?;
        let meta = file.metadata().map_err(|e| io_error(&e))?;
        if meta.is_dir() {
            return Err(HostError::new(
                "is_directory",
                format!("fs: {path:?} is a directory"),
            ));
        }
        let mut data = Vec::with_capacity(usize::try_from(meta.len().min(MAX_READ)).unwrap_or(0));
        file.take(MAX_READ + 1)
            .read_to_end(&mut data)
            .map_err(|e| io_error(&e))?;
        if data.len() as u64 > MAX_READ {
            return Err(HostError::new(
                "too_large",
                format!("fs: {path:?} is larger than {MAX_READ} bytes"),
            ));
        }
        Ok(data)
    }

    pub fn write(&self, path: &str, data: &[u8]) -> HostResult<()> {
        let real = self.check(path)?;
        std::fs::write(&real, data).map_err(|e| open_error(path, &real, &e))
    }

    fn list(&self, path: &str) -> HostResult<Vec<Entry>> {
        let real = self.check(path)?;
        let mut out = Vec::new();
        for entry in std::fs::read_dir(real).map_err(|e| io_error(&e))? {
            let entry = entry.map_err(|e| io_error(&e))?;
            // The entry itself, so a link is not a directory.
            let meta = entry.metadata().ok();
            out.push(Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: meta.as_ref().is_some_and(std::fs::Metadata::is_dir),
                size: meta.as_ref().map_or(0, std::fs::Metadata::len),
                mod_time: meta.as_ref().map_or(Date(0), modified),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn stat(&self, path: &str) -> HostResult<FileInfo> {
        let real = self.check(path)?;
        let meta = std::fs::metadata(&real).map_err(|e| io_error(&e))?;
        Ok(FileInfo {
            name: real
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            size: meta.len(),
            is_dir: meta.is_dir(),
            mod_time: modified(&meta),
            mode: permissions(&meta),
        })
    }

    pub fn exists(&self, path: &str) -> HostResult<bool> {
        self.check(path)?.try_exists().map_err(|e| io_error(&e))
    }

    fn mkdir(&self, path: &str) -> HostResult<()> {
        std::fs::create_dir_all(self.check(path)?).map_err(|e| io_error(&e))
    }

    fn movable(&self, path: &str, verb: &str) -> HostResult<PathBuf> {
        let real = self.check_with(path, resolve_entry)?;
        if self.is_root(&real) {
            return Err(HostError::bad_args(format!(
                "fs: {path:?} is one of the app's folders and cannot be {verb}"
            )));
        }
        Ok(real)
    }

    pub fn remove(&self, path: &str, recursive: bool) -> HostResult<()> {
        let real = self.movable(path, "removed")?;
        let done = match real.symlink_metadata() {
            // Like "rm -rf", which does not mind.
            Err(e) if recursive && e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(m) if !m.is_dir() => std::fs::remove_file(&real)
                // A directory link on Windows is removed as a directory.
                .or_else(|e| std::fs::remove_dir(&real).map_err(|_| e)),
            Ok(_) if recursive => std::fs::remove_dir_all(&real),
            Ok(_) => std::fs::remove_dir(&real),
        };
        done.map_err(|e| io_error(&e))
    }

    fn rename(&self, from: &str, to: &str) -> HostResult<()> {
        let from = self.movable(from, "moved")?;
        let to = self.check_with(to, resolve_entry)?;
        std::fs::rename(from, to).map_err(|e| io_error(&e))
    }
}

pub fn area(scope: &Arc<Scope>) -> Vec<Registration> {
    let on = |id: &'static str, f: fn(&Scope, &str) -> HostResult<Payload>| {
        let scope = scope.clone();
        blocking(id, move |mut args: Args| {
            let path: String = args.required("path")?;
            args.done()?;
            f(&scope, &path)
        })
    };
    let with = |id: &'static str, f: fn(&Scope, &str, Args) -> HostResult<()>| {
        let scope = scope.clone();
        blocking(id, move |mut args: Args| {
            let path: String = args.required("path")?;
            f(&scope, &path, args).map(|()| Payload::null())
        })
    };
    vec![
        on("krate/fs.readFile", |s, p| {
            Ok(Payload::bytes(s.read(p)?.into()))
        }),
        on("krate/fs.readText", |s, p| {
            encode(&*String::from_utf8_lossy(&s.read(p)?))
        }),
        on("krate/fs.readDir", |s, p| encode(&s.list(p)?)),
        on("krate/fs.stat", |s, p| encode(&s.stat(p)?)),
        on("krate/fs.exists", |s, p| encode(&s.exists(p)?)),
        on("krate/fs.mkdir", |s, p| {
            s.mkdir(p).map(|()| Payload::null())
        }),
        with("krate/fs.writeFile", |s, p, mut args| {
            let data = args.bytes("data")?;
            args.done()?;
            s.write(p, &data)
        }),
        with("krate/fs.writeText", |s, p, mut args| {
            let text: String = args.required("text")?;
            args.done()?;
            s.write(p, text.as_bytes())
        }),
        with("krate/fs.remove", |s, p, mut args| {
            let recursive = args.optional("recursive")?.unwrap_or(false);
            args.done()?;
            s.remove(p, recursive)
        }),
        with("krate/fs.rename", |s, from, mut args| {
            let to: String = args.required("to")?;
            args.done()?;
            s.rename(from, &to)
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
        secret: PathBuf,
        scope: Scope,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().expect("temp dir");
        let base = canonicalize(tmp.path()).expect("real path");
        let (root, outside) = (base.join("root"), base.join("outside"));
        for d in [&root, &outside] {
            fs::create_dir(d).expect("dir");
        }
        let secret = outside.join("secret.txt");
        fs::write(&secret, "s").expect("file");
        let scope = Scope::new([root.as_path()]).expect("scope");
        Fixture {
            _tmp: tmp,
            root,
            outside,
            secret,
            scope,
        }
    }

    fn code<T: std::fmt::Debug>(r: HostResult<T>) -> String {
        r.expect_err("an error").code.into_owned()
    }

    #[test]
    fn paths_cannot_climb_out() {
        let f = fixture();
        let text = |p: PathBuf| p.to_str().expect("utf-8").to_owned();
        for p in [
            "../outside/secret.txt".to_owned(),
            "sub/../../outside/secret.txt".to_owned(),
            text(f.secret.clone()),
            text(f.root.join("../outside/secret.txt")),
            text(f.root.join("x/../../outside/secret.txt")),
            text(f.root.join("../gone/x")),
            "../root-evil/x".to_owned(),
        ] {
            assert_eq!(code(f.scope.read(&p)), "permission_denied", "{p}");
            assert_eq!(code(f.scope.write(&p, b"x")), "permission_denied", "{p}");
            assert_eq!(
                code(f.scope.exists(&p)),
                "permission_denied",
                "{p} must not answer"
            );
            assert_eq!(code(f.scope.remove(&p, true)), "permission_denied", "{p}");
        }
        assert_eq!(fs::read(&f.secret).expect("still there"), b"s");
        let evil = f.root.with_file_name("root-evil");
        fs::create_dir(&evil).expect("dir");
        assert_eq!(
            code(f.scope.list(evil.to_str().expect("utf-8"))),
            "permission_denied"
        );
        let e = f.scope.read("../outside/secret.txt").expect_err("denied");
        let data = e.data.expect("data");
        assert_eq!(
            (data["permission"].as_str(), data["reason"].as_str()),
            (Some("fs"), Some("outside_scope"))
        );
        assert_eq!(code(f.scope.read("a\0b")), "bad_args");
    }

    #[cfg(unix)]
    #[test]
    fn links_cannot_lead_out() {
        use std::os::unix::fs::symlink;
        let f = fixture();
        let link = |to: &Path, name: &str| symlink(to, f.root.join(name)).expect("link");
        link(&f.outside, "dirlink");
        link(&f.secret, "filelink");
        link(Path::new("../outside"), "rellink");
        // Its target does not exist, but writing would create it.
        link(&f.outside.join("planted.txt"), "dangling");
        for p in [
            "filelink",
            "dirlink/secret.txt",
            "rellink/secret.txt",
            "dirlink/new.txt",
            "dangling",
        ] {
            assert_eq!(code(f.scope.read(p)), "permission_denied", "{p}");
            assert_eq!(code(f.scope.write(p, b"pwn")), "permission_denied", "{p}");
        }
        assert_eq!(code(f.scope.list("dirlink")), "permission_denied");
        // Removing a link never touches what it points at.
        f.scope.remove("filelink", false).expect("the link goes");
        f.scope.remove("dirlink", true).expect("the link goes");
        f.scope.remove("dangling", false).expect("the link goes");
        assert!(f.root.join("dirlink").symlink_metadata().is_err());
        assert_eq!(fs::read_dir(&f.outside).expect("dir").count(), 1);
        assert_eq!(fs::read(&f.secret).expect("still there"), b"s");
        // A link that stays inside is fine.
        fs::write(f.root.join("real.txt"), "r").expect("file");
        link(&f.root.join("real.txt"), "ok");
        assert_eq!(f.scope.read("ok").expect("inside"), b"r");
    }

    /// Made without admin rights, and how pnpm links packages.
    #[cfg(windows)]
    #[test]
    fn junctions_cannot_lead_out() {
        let f = fixture();
        krate_diag::paths::link_dir(&f.outside, &f.root.join("junction")).expect("a junction");
        assert_eq!(
            code(f.scope.read("junction/secret.txt")),
            "permission_denied"
        );
        assert_eq!(
            code(f.scope.write("junction/new.txt", b"x")),
            "permission_denied"
        );
        f.scope.remove("junction", true).expect("the junction goes");
        assert!(f.secret.exists(), "what it pointed at stays");
    }

    #[test]
    fn grants_cover_what_was_picked() {
        let f = fixture();
        let secret = f.secret.to_str().expect("utf-8").to_owned();
        f.scope.grant(&f.secret).expect("granted");
        assert_eq!(f.scope.read(&secret).expect("granted"), b"s");
        assert_eq!(
            code(f.scope.list(f.outside.to_str().expect("utf-8"))),
            "permission_denied"
        );
        assert_eq!(
            code(f.scope.remove(&secret, false)),
            "bad_args",
            "the user's file is not ours to delete"
        );
        assert!(f.scope.grant(&f.outside.join("no/such/dir")).is_err());
        f.scope
            .grant(&f.outside.join("save-as.txt"))
            .expect("a new file");
        f.scope
            .write(f.outside.join("save-as.txt").to_str().expect("utf-8"), b"x")
            .expect("saved");
    }

    #[test]
    fn everyday_operations() {
        let f = fixture();
        let s = &f.scope;
        s.mkdir("a/b").expect("mkdir");
        s.write("a/b/x \u{e9}#%.txt", b"hello").expect("write");
        let info = s.stat("a/b/x \u{e9}#%.txt").expect("stat");
        assert_eq!(
            (info.name.as_str(), info.size, info.is_dir),
            ("x \u{e9}#%.txt", 5, false)
        );
        s.rename("a/b/x \u{e9}#%.txt", "a/y.txt").expect("rename");
        let names: Vec<_> = s
            .list("a")
            .expect("list")
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        assert_eq!(names, [("b".to_owned(), true), ("y.txt".to_owned(), false)]);
        assert_eq!(
            (s.exists("a/y.txt"), s.exists("a/x")),
            (Ok(true), Ok(false))
        );
        assert_eq!(code(s.read("a/none")), "not_found");
        assert_eq!(code(s.read("a")), "is_directory");
        assert_eq!(code(s.write("a", b"x")), "is_directory");
        assert_eq!(
            code(s.remove(".", true)),
            "bad_args",
            "the app's folder stays"
        );
        assert!(s.remove("a", false).is_err(), "not empty");
        s.remove("a", true).expect("recursive");
        assert_eq!(s.exists("a"), Ok(false));
    }
}
