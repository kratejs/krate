//! The dialog that chooses files: that of the desktop portal, and without one
//! that of `zenity` or `kdialog`. The renderer draws none of its own.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use krate_native_platform::backend::{bus, portal};
use krate_native_platform::clipboard::local_paths;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, FileMode};
use krate_native_platform::{Error, Options, Result};
use tokio::runtime::Handle;
use zbus::zvariant::Value;

use super::fallback::Program;

const INTERFACE: &str = "org.freedesktop.portal.FileChooser";
/// The user may take a while.
const PATIENCE: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Files {
    runtime: Handle,
    /// Known soon after the start.
    offered: Arc<OnceLock<bool>>,
    /// Asked when there is no portal, or it fails.
    other: Option<Program>,
}

fn missing() -> Error {
    Error::Unsupported(
        "a file dialog without the desktop portal (xdg-desktop-portal), zenity or kdialog".into(),
    )
}

/// A path as the portal takes it: bytes that end with a zero.
fn bytes(path: &str) -> Value<'static> {
    let mut bytes = path.as_bytes().to_vec();
    bytes.push(0);
    Value::from(bytes)
}

/// Matches without regard to case, which the globs of the portal do not.
fn any_case(pattern: &str) -> String {
    if pattern.contains('[') {
        return pattern.into();
    }
    let mut out = String::new();
    for c in pattern.chars() {
        if c.is_ascii_alphabetic() {
            out.extend(['[', c.to_ascii_lowercase(), c.to_ascii_uppercase(), ']']);
        } else {
            out.push(c);
        }
    }
    out
}

async fn portal_choose(parent: u64, dialog: FileDialog) -> Result<Chosen> {
    let bus = bus::session("a file dialog").await?;
    if !portal::offers(&bus, INTERFACE).await {
        return Err(missing());
    }
    let (method, usual) = match dialog.mode {
        FileMode::Open => ("OpenFile", "Open File"),
        FileMode::Save => ("SaveFile", "Save File"),
        FileMode::Folder => ("OpenFile", "Select Folder"),
    };
    let title = if dialog.title.is_empty() {
        usual.to_owned()
    } else {
        dialog.title.clone()
    };
    let owner = if parent == 0 {
        String::new()
    } else {
        format!("x11:{parent:x}")
    };
    let asked = portal::request(&bus, INTERFACE, method, PATIENCE, |mut o| {
        o.insert("modal", Value::from(parent != 0));
        if Path::new(&dialog.dir).is_absolute() {
            o.insert("current_folder", bytes(&dialog.dir));
        }
        if dialog.mode == FileMode::Save {
            if !dialog.name.is_empty() {
                o.insert("current_name", Value::from(dialog.name.clone()));
            }
        } else {
            o.insert("multiple", Value::from(dialog.multiple));
            o.insert("directory", Value::from(dialog.mode == FileMode::Folder));
        }
        if !dialog.filters.is_empty() {
            let filters: Vec<(String, Vec<(u32, String)>)> = dialog
                .filters
                .iter()
                .map(|f| {
                    let globs = f.patterns.iter().map(|p| (0, any_case(p)));
                    (f.name.clone(), globs.collect())
                })
                .collect();
            o.insert("filters", Value::from(filters));
        }
        (owner, title, o)
    });
    let answer = asked
        .await
        .map_err(|e| Error::failed(format!("the desktop portal: {e}")))?;
    // Any other number says that the user did not choose.
    let Some((0, mut answer)) = answer else {
        return Ok(Chosen::new());
    };
    let uris = answer.remove("uris").map(Vec::<String>::try_from);
    let uris = uris.and_then(|u: std::result::Result<_, _>| u.ok());
    Ok(local_paths(&uris.unwrap_or_default().join("\n")))
}

/// The portal, then the program of a desktop.
async fn choose(parent: u64, dialog: FileDialog, other: Option<Program>) -> Result<Chosen> {
    let failed = match portal_choose(parent, dialog.clone()).await {
        Ok(chosen) => return Ok(chosen),
        Err(e) => e,
    };
    let Some(other) = other else {
        return Err(failed);
    };
    eprintln!("krate: {failed}; asking with {other} instead");
    let asked = tokio::task::spawn_blocking(move || other.choose(parent, &dialog));
    asked.await.map_err(|e| Error::failed(e.to_string()))?
}

/// Run with scripts/check-x11-chooser.sh on a disposable Xvfb session.
/// A program fallback would hide whether the portal actually answered.
#[test]
#[ignore = "requires the isolated D-Bus and X11 chooser fixture"]
fn x11_chooser_contract() {
    let mode = std::env::var("KRATE_TEST_CHOOSER").expect("chooser test mode");
    assert!(matches!(mode.as_str(), "absent" | "gtk"));
    let dir = tempfile::tempdir().expect("test directory");
    let file = dir.path().join("a note.txt");
    std::fs::write(&file, b"portal fixture").expect("create test note");
    let dialog = FileDialog {
        title: "Krate X11 chooser test".to_owned(),
        dir: dir.path().to_str().expect("UTF-8 path").to_owned(),
        ..Default::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let result = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(45), choose(0, dialog, None))
            .await
            .expect("the file chooser did not answer")
    });
    if mode == "absent" {
        let Err(Error::Unsupported(reason)) = result else {
            panic!("expected an unsupported dialog, got {result:?}");
        };
        assert!(reason.contains("desktop portal"), "{reason}");
        println!("ok: no desktop portal, zenity or kdialog returned Unsupported");
    } else {
        let chosen = result.expect("the desktop portal");
        assert_eq!(chosen, [file]);
        assert_eq!(
            std::fs::read(&chosen[0]).expect("open chosen note"),
            b"portal fixture"
        );
        println!("ok: the GTK desktop portal returned the selected note");
    }
}

impl Files {
    pub fn new(options: &Options) -> Self {
        let offered = Arc::new(OnceLock::new());
        let known = offered.clone();
        options.runtime.spawn(async move {
            let found = match bus::session("a file dialog").await {
                Ok(bus) => portal::offers(&bus, INTERFACE).await,
                Err(_) => false,
            };
            let _ = known.set(found);
        });
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        Self {
            runtime: options.runtime.clone(),
            offered,
            other: Program::find(std::env::var_os("PATH"), &desktop),
        }
    }

    /// The error tells the app why it has no file dialog, and the log too.
    pub fn available(&self) -> Result<()> {
        match self.offered.get() {
            Some(false) if self.other.is_none() => {
                let why = missing();
                eprintln!("krate: {why}");
                Err(why)
            }
            _ => Ok(()),
        }
    }

    pub fn choose(&self, parent: u64, dialog: FileDialog, answer: Answer<Chosen>) {
        let other = self.other.clone();
        self.runtime.spawn(async move {
            match choose(parent, dialog, other).await {
                Ok(chosen) => answer(chosen),
                // Asked before it was known that nothing can ask: whoever waits
                // hears that nothing was chosen, and the log why.
                Err(e) => {
                    eprintln!("krate: {e}");
                    answer(Chosen::new());
                }
            }
        });
    }
}
