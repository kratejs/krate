//! The directories of an app, by each system's conventions.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// Who the app is.
#[derive(Debug, Clone, Default)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub version: String,
}

/// | | Linux | macOS | Windows |
/// | --- | --- | --- | --- |
/// | data | `$XDG_DATA_HOME/<id>` | `~/Library/Application Support/<id>` | `%APPDATA%\<id>` |
/// | cache | `$XDG_CACHE_HOME/<id>` | `~/Library/Caches/<id>` | `%LOCALAPPDATA%\<id>\Cache` |
/// | config | `$XDG_CONFIG_HOME/<id>` | data, `config` | `%APPDATA%\<id>\Config` |
/// | log | `$XDG_STATE_HOME/<id>/log` | `~/Library/Logs/<id>` | `%LOCALAPPDATA%\<id>\Logs` |
/// | temp | `$XDG_RUNTIME_DIR/<id>` | the temporary directory | the temporary directory |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub config: PathBuf,
    pub log: PathBuf,
    pub temp: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Os {
    Unix,
    Mac,
    Windows,
}

struct System<'a> {
    os: Os,
    var: &'a dyn Fn(&str) -> Option<OsString>,
    temp: PathBuf,
    /// Keeps apart the users of a shared temporary directory.
    user: u32,
}

impl AppDirs {
    pub fn find(id: &str) -> Result<Self, String> {
        #[cfg(unix)]
        let user = rustix::process::getuid().as_raw();
        #[cfg(not(unix))]
        let user = 0;
        let os = if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Unix
        };
        Self::compute(
            id,
            &System {
                os,
                var: &|name| std::env::var_os(name),
                temp: std::env::temp_dir(),
                user,
            },
        )
    }

    fn compute(id: &str, s: &System) -> Result<Self, String> {
        // The XDG rules ignore relative values.
        let var = |name: &str| (s.var)(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = || var("HOME").ok_or("cannot find the home directory (is HOME set?)");
        Ok(match s.os {
            Os::Windows => {
                let missing = "%APPDATA% and %LOCALAPPDATA% are not set";
                let roaming = var("APPDATA").ok_or(missing)?.join(id);
                let local = var("LOCALAPPDATA").ok_or(missing)?.join(id);
                Self {
                    cache: local.join("Cache"),
                    config: roaming.join("Config"),
                    log: local.join("Logs"),
                    data: roaming,
                    temp: s.temp.join(id),
                }
            }
            Os::Mac => {
                let library = home()?.join("Library");
                let data = library.join("Application Support").join(id);
                Self {
                    cache: library.join("Caches").join(id),
                    config: data.join("config"),
                    log: library.join("Logs").join(id),
                    data,
                    temp: s.temp.join(id),
                }
            }
            Os::Unix => {
                let base = |name: &str, fallback: &str| match var(name) {
                    Some(dir) => Ok(dir),
                    None => home().map(|h| h.join(fallback)),
                };
                Self {
                    data: base("XDG_DATA_HOME", ".local/share")?.join(id),
                    cache: base("XDG_CACHE_HOME", ".cache")?.join(id),
                    config: base("XDG_CONFIG_HOME", ".config")?.join(id),
                    log: base("XDG_STATE_HOME", ".local/state")?.join(id).join("log"),
                    temp: match var("XDG_RUNTIME_DIR") {
                        Some(dir) => dir.join(id),
                        None => s.temp.join(format!("{id}-{}", s.user)),
                    },
                }
            }
        })
    }

    pub fn all(&self) -> [&PathBuf; 5] {
        [&self.data, &self.cache, &self.config, &self.log, &self.temp]
    }
}

/// Creates a directory for this user alone, and checks that it is theirs: the
/// name of the temporary one can be guessed, so somebody else may have made
/// it first.
pub fn ensure_private(dir: &PathBuf) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let found = std::fs::metadata(dir)?;
        if found.uid() != rustix::process::getuid().as_raw() {
            return Err(io::Error::other(format!(
                "{} belongs to another user; remove it or use another temporary directory",
                dir.display()
            )));
        }
        // One that was there before may be open to others.
        if found.mode() & 0o077 != 0 {
            let own = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(dir, own)?;
        }
    }
    Ok(())
}

/// Checks that no other user can rename a directory above this one, and so put
/// files of theirs in its place. On Windows the profile of the user, where the
/// cache is, has that from the system.
pub fn ensure_unswappable(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let user = rustix::process::getuid().as_raw();
        let group = rustix::process::getgid().as_raw();
        for above in krate_diag::paths::canonicalize(dir)?.ancestors().skip(1) {
            let found = std::fs::metadata(above)?;
            let mode = found.mode();
            // Root, and the number sandboxes show for users they do not map.
            let trusted = [user, 0, 65534].contains(&found.uid());
            // Under a sticky directory only the owner of a name can rename it.
            // A group of the user's own is the default of several systems.
            let others = mode & 0o002 != 0 || (mode & 0o020 != 0 && found.gid() != group);
            if !trusted || (others && mode & 0o1000 == 0) {
                return Err(io::Error::other(format!(
                    "other users can change {}",
                    above.display()
                )));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn each_system_has_its_places() {
        let vars = |list: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                let v = list.iter().find(|(k, _)| *k == name)?.1;
                Some(OsString::from(v))
            }
        };
        let show = |os, var: &dyn Fn(&str) -> Option<OsString>| {
            let s = System {
                os,
                var,
                temp: "/tmp".into(),
                user: 7,
            };
            AppDirs::compute("a.b", &s).map(|d| d.all().map(|p| p.to_string_lossy().into_owned()))
        };
        let plain = vars(&[("HOME", "/h"), ("XDG_CACHE_HOME", "relative")]);
        assert_eq!(
            show(Os::Unix, &plain).expect("dirs"),
            [
                "/h/.local/share/a.b",
                "/h/.cache/a.b",
                "/h/.config/a.b",
                "/h/.local/state/a.b/log",
                "/tmp/a.b-7"
            ]
        );
        let set = vars(&[
            ("XDG_DATA_HOME", "/d"),
            ("XDG_CACHE_HOME", "/c"),
            ("XDG_CONFIG_HOME", "/f"),
            ("XDG_STATE_HOME", "/s"),
            ("XDG_RUNTIME_DIR", "/r"),
        ]);
        assert_eq!(
            show(Os::Unix, &set).expect("dirs"),
            ["/d/a.b", "/c/a.b", "/f/a.b", "/s/a.b/log", "/r/a.b"]
        );
        assert_eq!(
            show(Os::Mac, &plain).expect("dirs"),
            [
                "/h/Library/Application Support/a.b",
                "/h/Library/Caches/a.b",
                "/h/Library/Application Support/a.b/config",
                "/h/Library/Logs/a.b",
                "/tmp/a.b"
            ]
        );
        let windows = vars(&[("APPDATA", "/r"), ("LOCALAPPDATA", "/l")]);
        assert_eq!(
            show(Os::Windows, &windows).expect("dirs"),
            [
                "/r/a.b",
                "/l/a.b/Cache",
                "/r/a.b/Config",
                "/l/a.b/Logs",
                "/tmp/a.b"
            ]
        );
        assert!(show(Os::Unix, &vars(&[])).is_err() && show(Os::Windows, &plain).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_new_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("temp dir");
        let dir = tmp.path().join("x/y");
        ensure_private(&dir).expect("created");
        let mode = std::fs::metadata(&dir)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(
            ensure_private(&PathBuf::from("/")).is_err(),
            "it belongs to root"
        );
    }
}
