//! The bundle that the shell runs in while an app is developed on a Mac. A
//! program has an identifier only when it is in one, and notifications, the menu
//! bar and the settings of the system need that.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::app::shell::{executable, file_safe};
use crate::package::macos::info_of_dev;

/// The identifier of a dev run, so that it is another app than the installed
/// one: `com.acme.app.dev`.
fn identifier(app_id: &str) -> String {
    let safe = |c: char| match c {
        'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' => c,
        _ => '-',
    };
    let id: String = app_id.chars().map(safe).collect();
    match id.trim_matches(['.', '-']) {
        "" => "com.example.app.dev".into(),
        id if id.ends_with(".dev") => id.into(),
        id => format!("{id}.dev"),
    }
}

/// Makes or refreshes `<dir>/<product>.app` around a copy of the shell and gives
/// the program in it. Costs next to nothing when nothing changed.
pub fn prepare(dir: &Path, shell: &Path, app_id: &str, product: &str) -> io::Result<PathBuf> {
    let name = file_safe(product);
    let app = dir.join(format!("{name}.app"));
    let contents = app.join("Contents");
    let program = contents.join("MacOS").join(&name);
    std::fs::create_dir_all(contents.join("MacOS"))?;

    let info = info_of_dev(&identifier(app_id), &name);
    let at = contents.join("Info.plist");
    let mut changed = std::fs::read_to_string(&at).ok().as_ref() != Some(&info);
    if changed {
        std::fs::write(&at, info)?;
        std::fs::write(contents.join("PkgInfo"), "APPL????")?;
    }
    let of = std::fs::metadata(shell)?;
    let same = std::fs::metadata(&program).is_ok_and(|have| {
        let newer = have.modified().ok() >= of.modified().ok();
        // Signing makes the copy another size.
        newer && have.len() >= of.len() / 2
    });
    if !same {
        // A program that runs is replaced and not written over.
        let new = program.with_extension("new");
        std::fs::copy(shell, &new)?;
        executable(&new)?;
        std::fs::rename(&new, &program)?;
        changed = true;
    }
    if changed && cfg!(target_os = "macos") {
        // Binds Info.plist to the program. Without a signature it runs too.
        let mut sign = Command::new("codesign");
        sign.args(["--force", "--sign", "-"]).arg(&app);
        let _ = sign.stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_around_the_shell() {
        assert_eq!(identifier("com.acme.app"), "com.acme.app.dev");
        assert_eq!(identifier("com.acme.app.dev"), "com.acme.app.dev");
        assert_eq!(identifier("a_b.c d"), "a-b.c-d.dev");
        assert_eq!(identifier("--"), "com.example.app.dev");

        let dir = tempfile::tempdir().expect("a directory");
        let shell = dir.path().join("krate-shell");
        std::fs::write(&shell, "one").expect("a shell");
        let make = || prepare(dir.path(), &shell, "com.acme.app", "A/B: C").expect("a bundle");
        let program = make();
        assert!(program.ends_with("A-B- C.app/Contents/MacOS/A-B- C"));
        let info = dir.path().join("A-B- C.app/Contents/Info.plist");
        let info = std::fs::read_to_string(info).expect("Info.plist");
        assert!(info.contains("<string>com.acme.app.dev</string>"), "{info}");
        assert!(!info.contains("CFBundleIconFile"), "{info}");

        let first = std::fs::metadata(&program).expect("the program");
        make();
        let second = std::fs::metadata(&program).expect("the program");
        assert_eq!(first.modified().ok(), second.modified().ok());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&shell, "a newer one").expect("a shell");
        make();
        if !cfg!(target_os = "macos") {
            assert_eq!(std::fs::read(&program).expect("it"), b"a newer one");
        }
    }
}
