//! Choosing files without the desktop portal: `zenity` or `kdialog`, when one of
//! them is installed. They take their arguments as they are; no shell is between.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use krate_native_platform::dialog::{Chosen, FileDialog, FileMode};
use krate_native_platform::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zenity,
    Kdialog,
}

#[derive(Debug, Clone)]
pub struct Program {
    kind: Kind,
    path: PathBuf,
}

impl std::fmt::Display for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.path.display().fmt(f)
    }
}

impl Program {
    /// The one installed in `path`. A desktop of KDE gets its own first.
    pub fn find(path: Option<OsString>, desktop: &str) -> Option<Self> {
        let path = path?;
        let mut kinds = [(Kind::Zenity, "zenity"), (Kind::Kdialog, "kdialog")];
        if desktop.split(':').any(|d| d.eq_ignore_ascii_case("kde")) {
            kinds.reverse();
        }
        kinds.iter().find_map(|&(kind, name)| {
            let mut all = std::env::split_paths(&path).map(|dir| dir.join(name));
            let path = all.find(|p| p.is_file())?;
            Some(Self { kind, path })
        })
    }

    fn arguments(&self, parent: u64, d: &FileDialog) -> Vec<String> {
        let start = if Path::new(&d.dir).is_absolute() {
            d.dir.trim_end_matches('/').to_owned()
        } else {
            String::new()
        };
        match self.kind {
            Kind::Zenity => zenity(d, &start),
            Kind::Kdialog => kdialog(parent, d, &start),
        }
    }

    /// Waits for the user. Canceling gives no files.
    pub fn choose(&self, parent: u64, dialog: &FileDialog) -> Result<Chosen> {
        let failed = |why: String| Error::failed(format!("{}: {why}", self.path.display()));
        let done = Command::new(&self.path)
            .args(self.arguments(parent, dialog))
            .stdin(Stdio::null())
            .output()
            .map_err(|e| failed(e.to_string()))?;
        match done.status.code() {
            Some(0) => {}
            // Both say so when the user cancels.
            Some(1) => return Ok(Chosen::new()),
            _ => {
                let said = String::from_utf8_lossy(&done.stderr).trim().to_owned();
                return Err(failed(format!("{}: {said}", done.status)));
            }
        }
        use std::os::unix::ffi::OsStrExt as _;
        let lines = done.stdout.split(|b| *b == b'\n').filter(|l| !l.is_empty());
        let paths = lines.map(|l| PathBuf::from(std::ffi::OsStr::from_bytes(l)));
        Ok(paths.collect())
    }
}

/// A name of a filter without the signs that end it.
fn plain(name: &str) -> String {
    name.replace(['|', '\n', '(', ')'], " ")
}

fn zenity(d: &FileDialog, start: &str) -> Vec<String> {
    let mut out = vec!["--file-selection".to_owned()];
    if !d.title.is_empty() {
        out.push(format!("--title={}", d.title));
    }
    match d.mode {
        FileMode::Save => {
            out.push("--save".into());
            if d.confirm_overwrite {
                out.push("--confirm-overwrite".into());
            }
        }
        FileMode::Folder => out.push("--directory".into()),
        FileMode::Open => {}
    }
    if d.multiple && d.mode != FileMode::Save {
        out.push("--multiple".into());
        out.push("--separator=\n".into());
    }
    // A directory ends with a slash, or it would be the name of a file.
    let name = if d.mode == FileMode::Save {
        d.name.as_str()
    } else {
        ""
    };
    if !start.is_empty() {
        out.push(format!("--filename={start}/{name}"));
    } else if !name.is_empty() {
        out.push(format!("--filename={name}"));
    }
    for f in &d.filters {
        out.push(format!(
            "--file-filter={} | {}",
            plain(&f.name),
            f.patterns.join(" ")
        ));
    }
    out
}

fn kdialog(parent: u64, d: &FileDialog, start: &str) -> Vec<String> {
    let mut out = Vec::new();
    if parent != 0 {
        out.push(format!("--attach={parent}"));
    }
    if !d.title.is_empty() {
        out.push(format!("--title={}", d.title));
    }
    if d.multiple && d.mode != FileMode::Save {
        out.push("--multiple".into());
        out.push("--separate-output".into());
    }
    out.push(
        match d.mode {
            FileMode::Open => "--getopenfilename",
            FileMode::Save => "--getsavefilename",
            FileMode::Folder => "--getexistingdirectory",
        }
        .into(),
    );
    let start = if start.is_empty() { "." } else { start };
    out.push(if d.mode == FileMode::Save && !d.name.is_empty() {
        format!("{start}/{}", d.name)
    } else {
        start.into()
    });
    if d.mode != FileMode::Folder && !d.filters.is_empty() {
        let filters: Vec<String> = d
            .filters
            .iter()
            .map(|f| format!("{} ({})", plain(&f.name), f.patterns.join(" ")))
            .collect();
        out.push(filters.join("\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_native_platform::dialog::FileFilter;
    use std::os::unix::fs::PermissionsExt as _;

    fn dialog(mode: FileMode) -> FileDialog {
        FileDialog {
            mode,
            title: "Pick a $(x) file".into(),
            dir: "/home/a b".into(),
            name: "new.txt".into(),
            filters: vec![FileFilter {
                name: "Text (plain)".into(),
                patterns: vec!["*.txt".into(), "*.md".into()],
            }],
            multiple: true,
            confirm_overwrite: true,
            ..FileDialog::default()
        }
    }

    /// A program of the name that writes its arguments and answers.
    fn fake(dir: &Path, name: &str, script: &str) {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("a program");
    }

    #[test]
    fn the_program_gets_the_dialog_and_gives_the_files() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = Some(dir.path().as_os_str().to_owned());
        assert!(Program::find(path.clone(), "GNOME").is_none());
        let log = dir.path().join("said");
        let script = format!(
            "printf '%s;' \"$@\" > '{}'\nprintf '/a b/one\\n/two\\n'",
            log.display()
        );
        fake(dir.path(), "zenity", &script);
        fake(dir.path(), "kdialog", "exit 1");
        let zenity = Program::find(path.clone(), "GNOME").expect("found");
        let chosen = zenity.choose(7, &dialog(FileMode::Open)).expect("chosen");
        assert_eq!(chosen, [PathBuf::from("/a b/one"), PathBuf::from("/two")]);
        let said = std::fs::read_to_string(&log).expect("run");
        assert_eq!(
            said,
            "--file-selection;--title=Pick a $(x) file;--multiple;--separator=\n;--filename=/home/a b/;--file-filter=Text  plain  | *.txt *.md;"
        );
        let kde = Program::find(path, "KDE").expect("found");
        assert_eq!(kde.kind, Kind::Kdialog);
        // Canceled.
        assert!(kde.choose(7, &dialog(FileMode::Save)).expect("answered").is_empty());
        assert_eq!(
            kde.arguments(7, &dialog(FileMode::Save)),
            [
                "--attach=7",
                "--title=Pick a $(x) file",
                "--getsavefilename",
                "/home/a b/new.txt",
                "Text  plain  (*.txt *.md)",
            ]
        );
        fake(dir.path(), "kdialog", "echo broken >&2; exit 3");
        let why = kde.choose(0, &dialog(FileMode::Folder)).expect_err("an error");
        assert!(why.to_string().contains("broken"), "{why}");
    }
}
