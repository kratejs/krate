//! The file of the running program, on Windows. It can be renamed there but
//! not replaced or deleted, and neither can the folder that holds it, so a
//! package manager cannot update the package this program runs from.
//!
//! Before one runs, the running file is moved out of the package and a copy
//! put where it was. No process runs the copy: the package manager replaces
//! it like any file, and when it fails or is stopped a working krate is still
//! there. The copy is a file of its own, so pnpm's store, which the original
//! is a hard link into, is not touched. The next krate deletes what was moved.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Frees the file of this program for a package manager. Does nothing on
/// other systems and for a program outside node_modules.
pub fn step_aside() -> io::Result<()> {
    if cfg!(windows) {
        let exe = std::env::current_exe()?;
        if let Some(dirs) = places(&exe, &std::env::temp_dir()) {
            move_away(&exe, &dirs)?;
        }
    }
    Ok(())
}

/// Deletes the files earlier upgrades moved, unless they still run.
pub fn sweep() {
    if cfg!(windows)
        && let Ok(exe) = std::env::current_exe()
        && let Some(dirs) = places(&exe, &std::env::temp_dir())
    {
        clean(&dirs);
    }
}

/// Where the running file goes: the temporary directory, or, when that is on
/// another drive (a rename does not cross drives), beside node_modules. Not
/// inside it: package managers delete what they do not know there. None for a
/// program no package manager installed.
fn places(exe: &Path, temp: &Path) -> Option<[PathBuf; 2]> {
    let beside: PathBuf = exe
        .components()
        .take_while(|c| c.as_os_str() != "node_modules")
        .collect();
    (beside != exe).then(|| [temp.join("krate-old"), beside.join(".krate").join("old")])
}

/// Moves `exe` to the first directory that takes it and leaves a copy.
fn move_away(exe: &Path, dirs: &[PathBuf]) -> io::Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("krate-{}-{stamp}.exe", std::process::id());
    let mut failed = io::Error::from(io::ErrorKind::NotFound);
    for dir in dirs {
        let moved = dir.join(&name);
        match std::fs::create_dir_all(dir).and_then(|()| std::fs::rename(exe, &moved)) {
            Ok(()) => {
                return match std::fs::copy(&moved, exe) {
                    Ok(_) => Ok(moved),
                    // Half a copy is worse than none.
                    Err(e) => {
                        let _ = std::fs::remove_file(exe);
                        std::fs::rename(&moved, exe)?;
                        Err(e)
                    }
                };
            }
            Err(e) => failed = e,
        }
    }
    Err(failed)
}

fn clean(dirs: &[PathBuf]) {
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(dir) else {
            continue;
        };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.starts_with("krate-") && name.ends_with(".exe") {
                let _ = std::fs::remove_file(f.path());
            }
        }
        // Only when empty.
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project whose krate.exe is a hard link into a store, as pnpm does.
    fn project(root: &Path) -> (PathBuf, PathBuf) {
        let bin = root.join("app/node_modules/.pnpm/c@1/node_modules/@krate/core-win32-x64/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let store = root.join("store.exe");
        std::fs::write(&store, "old").unwrap();
        std::fs::hard_link(&store, bin.join("krate.exe")).unwrap();
        (bin.join("krate.exe"), store)
    }

    #[test]
    fn a_plain_copy_takes_the_place_of_the_running_file() {
        let t = tempfile::tempdir().unwrap();
        let (exe, store) = project(t.path());
        // Open, as the file of a running program is.
        let running = std::fs::File::open(&exe).unwrap();
        let dirs = places(&exe, &t.path().join("temp")).unwrap();
        let moved = move_away(&exe, &dirs).unwrap();
        assert!(moved.starts_with(t.path().join("temp/krate-old")));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        // What a package manager writes here reaches neither the running
        // file nor the store.
        std::fs::write(&exe, "new").unwrap();
        for f in [&moved, &store] {
            assert_eq!(std::fs::read_to_string(f).unwrap(), "old");
        }
        drop(running);
        std::fs::write(dirs[0].join("notes.txt"), "").unwrap();
        clean(&dirs);
        assert!(!moved.exists() && dirs[0].join("notes.txt").exists());
        std::fs::remove_file(dirs[0].join("notes.txt")).unwrap();
        clean(&dirs);
        assert!(!dirs[0].exists());
    }

    #[test]
    fn another_place_is_used_when_the_first_cannot_be() {
        let t = tempfile::tempdir().unwrap();
        let (exe, _) = project(t.path());
        let temp = t.path().join("temp");
        std::fs::write(&temp, "a file").unwrap();
        let dirs = places(&exe, &temp).unwrap();
        assert_eq!(dirs[1], t.path().join("app/.krate/old"));
        let moved = move_away(&exe, &dirs).unwrap();
        assert!(moved.starts_with(&dirs[1]));
        // With no place at all the program stays as it was.
        assert!(move_away(&exe, &dirs[..1]).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
    }

    #[test]
    fn a_program_nobody_installed_is_left_alone() {
        assert_eq!(
            places(Path::new("/opt/krate/krate.exe"), Path::new("/t")),
            None
        );
    }
}
