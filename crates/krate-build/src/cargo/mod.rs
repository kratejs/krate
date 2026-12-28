//! What the uses of Rust in a project share: API routes ([`crate::rustapi`])
//! and the host code of native apps. Each is a package that Krate writes below
//! `.krate`, whose modules are the user's files, compiled with the user's cargo.

mod manifest;
pub mod modules;
mod report;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use krate_diag::Diagnostic;

pub use manifest::{Host, Project, STARTER, starter};
pub use report::Report;

macro_rules! crate_files {
    ($($name:literal),* $(,)?) => {
        &[$((concat!("src/", $name), include_str!(concat!("../rustapi/krate/src/", $name)))),*]
    };
}

const KRATE_MANIFEST: &str = include_str!("../rustapi/krate/Cargo.toml.in");
const KRATE_FILES: &[(&str, &str)] = crate_files![
    "lib.rs",
    "cookie.rs",
    "error.rs",
    "form.rs",
    "listen.rs",
    "native/ctx.rs",
    "native/guard.rs",
    "native/mod.rs",
    "native/reply.rs",
    "native/sdk/app.rs",
    "native/sdk/automation.rs",
    "native/sdk/badge.rs",
    "native/sdk/chrome.rs",
    "native/sdk/client.rs",
    "native/sdk/clipboard.rs",
    "native/sdk/cookies.rs",
    "native/sdk/crash.rs",
    "native/sdk/db.rs",
    "native/sdk/dialog.rs",
    "native/sdk/downloads.rs",
    "native/sdk/extension.rs",
    "native/sdk/fs.rs",
    "native/sdk/kv.rs",
    "native/sdk/login.rs",
    "native/sdk/media.rs",
    "native/sdk/menu.rs",
    "native/sdk/mod.rs",
    "native/sdk/notify.rs",
    "native/sdk/offscreen.rs",
    "native/sdk/os.rs",
    "native/sdk/page.rs",
    "native/sdk/port.rs",
    "native/sdk/power.rs",
    "native/sdk/remote.rs",
    "native/sdk/screen.rs",
    "native/sdk/shortcut.rs",
    "native/sdk/theme.rs",
    "native/sdk/tray.rs",
    "native/sdk/updater.rs",
    "native/sdk/window.rs",
    "native/sdk/worker.rs",
    "native/serve.rs",
    "native/signal.rs",
    "native/stream.rs",
    "request.rs",
    "response.rs",
    "revalidate.rs",
    "server.rs",
    "state.rs",
    "values.rs",
];
macro_rules! wire_files {
    ($($name:literal),* $(,)?) => {
        &[$((concat!("src/", $name), include_str!(concat!("../../../krate-native-proto/src/", $name)))),*]
    };
}

/// What the shell of an app and its host code agree on. They are the files that
/// the shell is compiled with.
const WIRE_FILES: &[(&str, &str)] = wire_files![
    "transport.rs",
    "wire/date.rs",
    "wire/de.rs",
    "wire/frame.rs",
    "wire/mod.rs",
    "wire/reader.rs",
    "wire/ser.rs",
    "wire/value.rs",
];

/// Pins the versions of the host's own dependencies for a project without a
/// Cargo.lock, so every machine compiles the same code.
const LOCK: &str = include_str!("../rustapi/host.lock");

/// `cargo 1.90.0 (...)`: its version line, or what is wrong with it.
pub fn version(root: &Path, least: (u32, u32), what: &str) -> Result<String, String> {
    let out = Command::new("cargo")
        .arg("--version")
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| "cargo was not found on PATH".to_owned())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(format!("cargo does not run: {why}"));
    }
    let mut numbers = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .split('.')
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let found = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    if found < least {
        return Err(format!(
            "{text} is too old: {what} need {}.{} or newer (rustup update stable)",
            least.0, least.1
        ));
    }
    Ok(text)
}

/// A package that Krate writes for the user's sources.
#[derive(Debug, Clone)]
pub struct Package {
    root: PathBuf,
    /// Its directory.
    pub dir: PathBuf,
    /// The name of the package and its program.
    pub name: String,
    /// What messages call the sources: "Rust API routes".
    what: &'static str,
    target: PathBuf,
    /// Other projects use the target directory too.
    shared: bool,
}

impl Package {
    /// `cache` is the name of the target directory in `.krate/cache`.
    pub fn new(root: &Path, dir: PathBuf, name: &str, cache: &str, what: &'static str) -> Self {
        let set = std::env::var_os("KRATE_RUST_API_TARGET_DIR").filter(|d| !d.is_empty());
        let shared = set.is_some();
        let target = match set {
            Some(d) => root.join(d),
            None => match outside_cache(root) {
                Some(d) => d.join(cache),
                None => root.join(".krate").join("cache").join(cache),
            },
        };
        let name = if shared {
            // Projects that share a target directory must not share a file in it.
            let id = blake3::hash(root.to_string_lossy().as_bytes()).to_hex();
            format!("{name}-{}", &id[..8])
        } else {
            name.to_owned()
        };
        Self {
            root: root.to_owned(),
            dir,
            name,
            what,
            target,
            shared,
        }
    }

    /// Whether the next compile starts from nothing (a minute, not a second).
    /// Each profile compiles the crates for itself, and so does each target.
    pub fn is_first_build(&self, release: bool, triple: Option<&str>) -> bool {
        let dir = triple.map_or_else(|| self.target.clone(), |t| self.target.join(t));
        !dir.join(if release { "release" } else { "debug" }).is_dir()
    }

    /// Writes the crate `krate`, the generated sources and the manifest.
    /// Sources of an earlier build that are not in `sources` go.
    pub fn write(
        &self,
        sources: &BTreeMap<PathBuf, String>,
        manifest: &str,
        project: &Project,
    ) -> std::io::Result<()> {
        write_crate(&crate_dir(&self.root))?;
        remove_others(&self.dir.join("src"), sources);
        for (path, text) in sources {
            write(path, text)?;
        }
        write(&self.dir.join("Cargo.toml"), manifest)?;
        seed_lock(&self.dir, project)
    }

    /// The command that compiles the program.
    pub fn command(&self, release: bool, triple: Option<&str>) -> Command {
        if !self.shared {
            limit_size(&self.target, self.what);
        }
        let mut cmd = Command::new("cargo");
        // From the project's root: its rust-toolchain.toml and
        // .cargo/config.toml apply. The flag wins over CARGO_TARGET_DIR.
        cmd.current_dir(&self.root)
            .args([
                "build",
                "--message-format=json",
                "--color=never",
                "--manifest-path",
            ])
            .arg(self.dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&self.target)
            .args(["--bin", &self.name]);
        if release {
            cmd.arg("--release");
        }
        if let Some(triple) = triple {
            cmd.args(["--target", triple]);
        }
        cmd
    }

    /// Reads what the command left: the program, and the report of the rest.
    pub fn finish(
        &self,
        ok: bool,
        stdout: &str,
        stderr: &str,
        lines: &Lines,
    ) -> Result<(PathBuf, Report), Vec<Diagnostic>> {
        let mut report = Report::read(stdout, &self.name, &self.root, &self.dir, lines);
        if !ok {
            if report.errors.is_empty() {
                report.errors.push(Diagnostic::error(format!(
                    "cargo could not build the {}:\n{}",
                    self.what,
                    cargo_errors(stderr)
                )));
            }
            return Err(report.errors);
        }
        let Some(exe) = report.executable.take() else {
            let message = format!("cargo named no executable for the {}", self.what);
            return Err(vec![Diagnostic::error(message)]);
        };
        if !self.shared {
            record_size(&self.target);
        }
        Ok((exe, report))
    }
}

/// Writes the sources of the crate `krate`.
pub fn write_crate(dir: &Path) -> std::io::Result<()> {
    for (file, text) in KRATE_FILES.iter().chain(WIRE_FILES) {
        write(&dir.join(file), text)?;
    }
    write(&dir.join("Cargo.toml"), KRATE_MANIFEST)
}

/// The crate that the sources of the user take as `krate`.
pub fn crate_dir(root: &Path) -> PathBuf {
    root.join(".krate").join("rust-api").join("krate")
}

/// Where cargo's output goes for a project with "%" in its path: LLVM's
/// linker takes each one in the name of its output for a random digit, and
/// then finds no such folder. A folder of the user's cache, for this project
/// alone. None for every other project.
pub fn outside_cache(root: &Path) -> Option<PathBuf> {
    if !root.to_string_lossy().contains('%') {
        return None;
    }
    let var = |k: &str| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let user = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    let id = blake3::hash(root.to_string_lossy().as_bytes()).to_hex();
    Some(
        user.unwrap_or_else(std::env::temp_dir)
            .join("krate")
            .join("rust-api")
            .join(&id[..16]),
    )
}

/// Writes a file unless it has that text: cargo compiles what is newer.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == text.as_bytes()) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, text)
}

pub(crate) fn slashed(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// `file` as a path from the directory `from`: absolute when they are on
/// different drives. Both are resolved, so `..` never crosses a link.
pub fn relative(from: &Path, file: &Path) -> std::io::Result<String> {
    let (from, file) = (
        krate_diag::paths::canonicalize(from)?,
        krate_diag::paths::canonicalize(file)?,
    );
    let shared = from
        .components()
        .zip(file.components())
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        return Ok(slashed(&file));
    }
    let mut out = "../".repeat(from.components().count() - shared);
    let rest: PathBuf = file.components().skip(shared).collect();
    out.push_str(&slashed(&rest));
    Ok(out)
}

/// A line of generated code, by file and number, that stands for a place in
/// the user's file.
pub type Lines = BTreeMap<(PathBuf, i64), (PathBuf, i64, i64)>;

/// Removes generated files whose sources are gone. Empty folders stay.
fn remove_others(dir: &Path, keep: &BTreeMap<PathBuf, String>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            remove_others(&p, keep);
        } else if !keep.contains_key(&p) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// The project's lock file is taken over when it changed; without one the
/// host keeps its own, which starts as the embedded one.
fn seed_lock(host: &Path, project: &Project) -> std::io::Result<()> {
    let (lock, mark) = (host.join("Cargo.lock"), host.join("Cargo.lock.from"));
    let text = match project.lock() {
        Some(p) => std::fs::read_to_string(p)?,
        None => LOCK.to_owned(),
    };
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    if lock.is_file() && std::fs::read_to_string(&mark).is_ok_and(|m| m == hash) {
        return Ok(());
    }
    std::fs::write(&lock, text)?;
    std::fs::write(&mark, hash)
}

pub enum CompileError {
    Failed(Vec<Diagnostic>),
    /// `cancel` was set: a newer edit compiles instead.
    Cancelled,
}

impl From<Diagnostic> for CompileError {
    fn from(d: Diagnostic) -> Self {
        CompileError::Failed(vec![d])
    }
}

/// Copies the executable beside its manifest under a name of its content: a
/// host that runs is never written to.
pub fn install(exe: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let hash = blake3::hash(&std::fs::read(exe)?).to_hex();
    let to = dir.join(format!(
        "host-{}{}",
        &hash[..16],
        std::env::consts::EXE_SUFFIX
    ));
    if !to.is_file() {
        let next = dir.join(format!("next-{}", std::process::id()));
        std::fs::copy(exe, &next)?;
        std::fs::rename(&next, &to)?;
    }
    Ok(to)
}

/// Windows keeps the file of a host that still runs; a later build removes it.
pub fn remove_old_hosts(dir: &Path, keep: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("host-") && e.path() != keep {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Files under `dir`, in MiB.
fn size_mb(dir: &Path) -> u64 {
    fn walk(d: &Path) -> u64 {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => walk(&e.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    }
    walk(dir) >> 20
}

const SIZE_FILE: &str = "krate-size";

/// Remembers how large the first build made the target directory.
fn record_size(target: &Path) {
    let f = target.join(SIZE_FILE);
    if !f.exists() {
        let _ = std::fs::write(f, size_mb(target).to_string());
    }
}

/// Cargo never removes what older versions of a dependency left. Once the
/// target directory has grown to twice its first size and 512 MiB more, it
/// starts over.
fn limit_size(target: &Path, what: &str) {
    let first = std::fs::read_to_string(target.join(SIZE_FILE))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(first) = first
        && size_mb(target) > first * 2 + 512
    {
        krate_diag::errln!("  > removing the old cargo output of the {what}");
        let _ = std::fs::remove_dir_all(target);
    }
}

/// The files of cargo's dep-info beside the executable.
pub fn inputs(exe: &Path) -> BTreeSet<PathBuf> {
    let text = std::fs::read_to_string(exe.with_extension("d")).unwrap_or_default();
    let list = text.lines().next().unwrap_or("");
    let list = list.split_once(": ").map_or("", |x| x.1);
    let mut out = BTreeSet::new();
    let mut cur = String::new();
    let mut c = list.chars().peekable();
    while let Some(x) = c.next() {
        match x {
            '\\' if c.peek() == Some(&' ') => {
                cur.push(' ');
                c.next();
            }
            ' ' => {
                out.insert(clean(Path::new(&std::mem::take(&mut cur))));
            }
            x => cur.push(x),
        }
    }
    out.insert(clean(Path::new(&cur)));
    out.retain(|p| p.is_absolute() && !p.components().any(|c| c.as_os_str() == ".krate"));
    out
}

/// Resolves `.` and `..` by name.
pub fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Cargo's own complaint (a crate that does not exist, no network) without
/// its progress lines.
fn cargo_errors(stderr: &str) -> String {
    let from = stderr.find("error").unwrap_or(0);
    let lines: Vec<&str> = stderr[from..].lines().take(40).collect();
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(t.path()).unwrap();
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        (t, root)
    }

    #[test]
    fn dep_info_lists_the_inputs() {
        let (_t, root) = project(&[]);
        let exe = root.join("host.exe");
        let a = root.join("my app/src/api/a.rs");
        let line = format!(
            "{}: {} {}",
            exe.display(),
            a.to_string_lossy().replace(' ', "\\ "),
            root.join(".krate/x/lib.rs").display()
        );
        std::fs::write(root.join("host.d"), line).unwrap();
        assert_eq!(inputs(&exe), BTreeSet::from([a]));
    }

    #[test]
    fn the_target_directory_starts_over_when_it_grew() {
        let (_t, root) = project(&[("t/krate-size", "0"), ("t/lib", "x")]);
        limit_size(&root.join("t"), "routes");
        assert!(root.join("t/lib").exists());
        let f = std::fs::File::create(root.join("t/big")).unwrap();
        f.set_len(600 << 20).unwrap();
        limit_size(&root.join("t"), "routes");
        assert!(!root.join("t").exists());
    }

    #[test]
    fn a_percent_sign_moves_the_cargo_output() {
        assert_eq!(outside_cache(Path::new("/p/app")), None);
        let a = outside_cache(Path::new("/p/50% app")).unwrap();
        assert!(a.is_absolute() && !a.starts_with("/p"), "{a:?}");
        assert_ne!(a, outside_cache(Path::new("/p/60% app")).unwrap());
    }
}
