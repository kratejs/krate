//! How this copy of the app came to the machine. A store delivers updates by
//! itself and does not let an app replace its files.

use std::path::Path;

use serde::Deserialize;

/// Written by the packager next to the program, on macOS in
/// `Contents/Resources`.
const MARKER: &str = "krate-dist.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    #[default]
    #[serde(rename = "")]
    Direct,
    Flatpak,
    Snap,
    /// The Mac App Store.
    Mas,
    /// The Microsoft Store.
    MsStore,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Distribution {
    pub store: Store,
    /// Instead of the system and processor in the feed of updates, such as
    /// `darwin-universal`.
    pub target: String,
}

struct System<'a> {
    os: &'a str,
    has: &'a dyn Fn(&str) -> bool,
    in_flatpak: bool,
}

impl Distribution {
    pub fn find(program: &Path) -> Self {
        Self::detect(
            program,
            &System {
                os: std::env::consts::OS,
                has: &|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()),
                in_flatpak: Path::new("/.flatpak-info").exists(),
            },
        )
    }

    fn detect(program: &Path, s: &System) -> Self {
        let dir = program.parent().unwrap_or(Path::new(""));
        let mut markers = vec![dir.join(MARKER)];
        if s.os == "macos" {
            markers.push(dir.with_file_name("Resources").join(MARKER));
        }
        let marker = markers.iter().find_map(|m| std::fs::read(m).ok());
        let mut found: Self = marker
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        found.store = match s.os {
            "linux" if s.in_flatpak || (s.has)("FLATPAK_ID") => Store::Flatpak,
            "linux" if (s.has)("SNAP_NAME") && (s.has)("SNAP") => Store::Snap,
            "macos" if (s.has)("APP_SANDBOX_CONTAINER_ID") => Store::Mas,
            _ => found.store,
        };
        found
    }

    /// Who updates the app, when that is not the app itself.
    pub fn updated_by(&self) -> Option<&'static str> {
        Some(match self.store {
            Store::Direct => return None,
            Store::Flatpak => {
                "this copy was installed from Flatpak, which delivers updates (flatpak update)"
            }
            Store::Snap => {
                "this copy was installed from a snap, which updates itself (snap refresh)"
            }
            Store::Mas => "this copy came from the Mac App Store, which delivers updates",
            Store::MsStore => "this copy came from the Microsoft Store, which delivers updates",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_shows_in_the_environment_or_the_marker() {
        let dir = tempfile::tempdir().expect("temp dir");
        let program = dir.path().join("A.app/Contents/MacOS/a");
        std::fs::create_dir_all(program.parent().expect("a parent")).expect("a directory");
        let resources = dir.path().join("A.app/Contents/Resources");
        std::fs::create_dir_all(&resources).expect("a directory");
        let find = |os: &str, vars: &[&str], in_flatpak| {
            let has = |name: &str| vars.contains(&name);
            let system = System {
                os,
                has: &has,
                in_flatpak,
            };
            Distribution::detect(&program, &system)
        };
        assert_eq!(find("linux", &[], false), Distribution::default());
        assert_eq!(find("linux", &["FLATPAK_ID"], false).store, Store::Flatpak);
        assert_eq!(find("linux", &[], true).store, Store::Flatpak);
        assert_eq!(find("linux", &["SNAP_NAME"], false).store, Store::Direct);
        assert_eq!(
            find("linux", &["SNAP_NAME", "SNAP"], false).store,
            Store::Snap
        );
        let sandbox = find("macos", &["APP_SANDBOX_CONTAINER_ID"], false);
        assert!(sandbox.updated_by().is_some());
        std::fs::write(resources.join(MARKER), r#"{"target":"darwin-universal"}"#)
            .expect("written");
        let found = find("macos", &[], false);
        assert_eq!(
            (found.updated_by(), &*found.target),
            (None, "darwin-universal")
        );
        std::fs::write(program.with_file_name(MARKER), r#"{"store":"msstore"}"#).expect("written");
        assert_eq!(find("windows", &[], false).store, Store::MsStore);
    }
}
