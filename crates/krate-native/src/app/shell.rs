//! The program that runs an app directory, and the copy of it that people start.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// Names a shell for every command.
pub const VAR: &str = "KRATE_SHELL";

/// A system and a processor, by the names of Go: `linux/amd64`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub os: String,
    pub arch: String,
}

impl Default for Target {
    /// This machine.
    fn default() -> Self {
        let os = match std::env::consts::OS {
            "macos" => "darwin",
            os => os,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            arch => arch,
        };
        Self {
            os: os.into(),
            arch: arch.into(),
        }
    }
}

impl Target {
    /// Reads `<os>/<arch>`; empty is this machine.
    pub fn parse(text: &str) -> Option<Self> {
        if text.is_empty() {
            return Some(Self::default());
        }
        let (os, arch) = text.split_once('/')?;
        let os = if os == "macos" { "darwin" } else { os };
        let known = ["linux", "darwin", "windows"].contains(&os);
        (known && ["amd64", "arm64"].contains(&arch)).then(|| Self {
            os: os.into(),
            arch: arch.into(),
        })
    }

    /// The file name of a program there.
    pub fn program(&self, name: &str) -> String {
        let ending = if self.os == "windows" { ".exe" } else { "" };
        format!("{name}{ending}")
    }
}

/// What an app needs of a shell that not every app does. Shells without them
/// are smaller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    /// QuickJS, for TypeScript host code in the process of the shell.
    pub typescript: bool,
    /// SQLite, for the areas `kv` and `db`.
    pub sqlite: bool,
}

impl Parts {
    pub const ALL: Self = Self {
        typescript: true,
        sqlite: true,
    };

    /// The name of the shell with just these parts, without its ending.
    pub fn program(self) -> &'static str {
        match (self.typescript, self.sqlite) {
            (true, true) => "krate-shell",
            (true, false) => "krate-shell-ts",
            (false, true) => "krate-shell-db",
            (false, false) => "krate-shell-lean",
        }
    }
}

/// Where a shell may be.
#[derive(Debug, Clone, Default)]
pub struct Lookup {
    /// `--shell`. Empty and `auto` leave it to the other places.
    pub asked: String,
    pub var: Option<OsString>,
    /// The running `krate`, whose package has the shell next to it.
    pub krate: Option<PathBuf>,
}

impl Lookup {
    pub fn of_process(asked: &str) -> Self {
        Self {
            asked: asked.into(),
            var: std::env::var_os(VAR),
            krate: std::env::current_exe().ok(),
        }
    }

    /// The shell with everything for a target. A path that somebody gave has to
    /// exist.
    pub fn find(&self, target: &Target) -> Result<PathBuf, String> {
        self.find_with(target, Parts::ALL)
    }

    /// The smallest shell with some parts.
    pub fn find_with(&self, target: &Target, parts: Parts) -> Result<PathBuf, String> {
        let given = |path: &Path| !path.as_os_str().is_empty() && path != "auto";
        let asked = Path::new(&self.asked);
        if given(asked) {
            return if asked.is_file() {
                Ok(asked.to_owned())
            } else {
                Err(format!(
                    "the shell binary {} does not exist",
                    asked.display()
                ))
            };
        }
        if let Some(path) = self.var.as_ref().map(Path::new).filter(|p| given(p)) {
            return if path.is_file() {
                Ok(path.to_owned())
            } else {
                let path = path.display();
                Err(format!("${VAR} names {path}, which does not exist"))
            };
        }
        let name = target.program(Parts::ALL.program());
        // The program may be behind a link that npm made.
        let krate = self.krate.as_ref().filter(|_| *target == Target::default());
        let real = krate.map(|k| krate_diag::paths::canonicalize(k).unwrap_or_else(|_| k.clone()));
        let beside = |name: &str| {
            let path = real.as_ref()?.with_file_name(target.program(name));
            path.is_file().then_some(path)
        };
        let found = beside(parts.program()).or_else(|| beside(Parts::ALL.program()));
        found.ok_or_else(|| {
            format!(
                "no {name} for {}/{} found. It is looked for in --shell, ${VAR} and next to the krate executable (the @krate/core-<platform> package has it there). Reinstall @krate/core, pass --shell <path>, or set {VAR}",
                target.os, target.arch
            )
        })
    }
}

/// A product name that is a file name on every system.
pub fn file_safe(name: &str) -> String {
    let safe = |c: char| {
        if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
            '-'
        } else {
            c
        }
    };
    let name: String = name.chars().map(safe).collect();
    let name = name.trim_matches(['.', ' ']);
    if name.is_empty() {
        "app".into()
    } else {
        name.into()
    }
}

/// Copies the files of a directory, with their modes and links.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy_tree(&path, &to)?;
        } else {
            // A link becomes the file it names, which Windows can have too.
            std::fs::copy(&path, &to)?;
        }
    }
    Ok(())
}

/// Lays out what people run, as `<out>/<os>-<arch>/<product>` with the app next
/// to it, and gives the path of the program.
pub fn distribute(
    out: &Path,
    app: &Path,
    shell: &Path,
    product: &str,
    target: &Target,
) -> io::Result<PathBuf> {
    let dir = out.join(format!("{}-{}", target.os, target.arch));
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    copy_tree(app, &dir.join("app"))?;
    let program = dir.join(target.program(&file_safe(product)));
    std::fs::copy(shell, &program)?;
    executable(&program)?;
    Ok(program)
}

/// Lets everybody run a file.
pub fn executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let t = |s: &str| Target::parse(s).map(|t| format!("{}/{}", t.os, t.arch));
        assert_eq!(t("macos/arm64").as_deref(), Some("darwin/arm64"));
        assert_eq!(t("windows/amd64").as_deref(), Some("windows/amd64"));
        for bad in ["linux", "plan9/amd64", "linux/386", "/", "linux/"] {
            assert_eq!(t(bad), None, "{bad}");
        }
        assert_eq!(Target::parse(""), Some(Target::default()));
    }

    #[test]
    fn a_shell_is_found_in_order() {
        let dir = tempfile::tempdir().expect("a directory");
        let here = Target::default();
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, name).expect("written");
            path
        };
        let krate = file("krate");
        let mut l = Lookup {
            krate: Some(krate),
            ..Lookup::default()
        };
        assert!(l.find(&here).unwrap_err().contains("--shell"));
        let beside = file(&here.program("krate-shell"));
        let real = krate_diag::paths::canonicalize(&beside).expect("there");
        assert_eq!(l.find(&here), Ok(real));
        // The one beside krate is for this machine.
        let other = if here.arch == "arm64" {
            "amd64"
        } else {
            "arm64"
        };
        let other = Target::parse(&format!("linux/{other}")).expect("a target");
        assert!(l.find(&other).is_err());
        l.var = Some(file("of-var").into());
        assert_eq!(l.find(&other), Ok(dir.path().join("of-var")));
        l.asked = "auto".into();
        assert_eq!(l.find(&here), Ok(dir.path().join("of-var")));
        l.asked = dir.path().join("gone").to_string_lossy().into_owned();
        assert!(l.find(&here).unwrap_err().contains("does not exist"));
        l.asked = String::new();
        l.var = Some(dir.path().join("gone").into());
        assert!(l.find(&here).unwrap_err().starts_with("$KRATE_SHELL"));
    }

    #[test]
    fn product_names_as_files() {
        assert_eq!(file_safe("My App"), "My App");
        assert_eq!(file_safe("a/b: \"c\"?."), "a-b- -c--");
        assert_eq!(file_safe(" .. "), "app");
        assert_eq!(file_safe("Notizb\u{fc}cher"), "Notizb\u{fc}cher");
    }
}
