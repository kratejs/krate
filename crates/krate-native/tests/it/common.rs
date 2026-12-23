//! Projects that live as long as a test.

use std::path::{Path, PathBuf};

use krate_config::Config;
use krate_diag::Diagnostic;
use krate_native::Project;

pub struct Files {
    _dir: tempfile::TempDir,
    root: PathBuf,
    pub config: Config,
}

pub fn files(all: &[(&str, &str)]) -> Files {
    let dir = tempfile::Builder::new().prefix("app \u{e9} #1 ").tempdir();
    let dir = dir.expect("a directory");
    // As a build has it: the temporary directory of macOS is behind a link.
    let root = krate_diag::paths::canonicalize(dir.path()).expect("the directory");
    let out = Files {
        _dir: dir,
        root,
        config: Config {
            pages_dir: "src/pages".into(),
            public_dir: "public".into(),
            ..Config::default()
        },
    };
    for (path, text) in all {
        out.write(path, text);
    }
    out
}

impl Files {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().expect("below the root")).expect("directories");
        std::fs::write(path, content).expect("written");
    }

    pub fn with(mut self, change: impl FnOnce(&mut Config)) -> Self {
        change(&mut self.config);
        self
    }

    pub fn project(&self) -> Project<'_> {
        Project::read(self.root(), &self.config)
    }
}

/// Writes a script that can be started at once. Another process does it: a test
/// that starts a program at this moment would hold a file of this one open, and
/// the system runs no file that somebody may still write.
#[cfg(unix)]
pub fn script(path: &Path, text: &str) {
    let mut command = std::process::Command::new("sh");
    let done = command
        .args(["-c", "printf %s \"$1\" >\"$0\" && chmod 755 \"$0\""])
        .arg(path)
        .arg(text)
        .status();
    assert!(done.expect("sh runs").success(), "{}", path.display());
}

/// Each as `code file:line`, and every one tells what to do.
pub fn places(all: &[Diagnostic]) -> Vec<String> {
    assert!(all.iter().all(|d| !d.hint.is_empty()), "{all:#?}");
    let place = |d: &Diagnostic| format!("{} {}:{}", d.code.as_str(), d.file, d.line);
    all.iter().map(place).collect()
}
