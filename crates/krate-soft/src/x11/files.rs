//! The dialog that chooses files: that of the desktop portal. The renderer draws
//! none of its own.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use krate_native_platform::backend::{bus, portal};
use krate_native_platform::clipboard::local_paths;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, FileMode};
use krate_native_platform::{Error, Options, Result};
use tokio::runtime::Handle;
use zbus::zvariant::Value;

const INTERFACE: &str = "org.freedesktop.portal.FileChooser";
/// The user may take a while.
const PATIENCE: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Files {
    runtime: Handle,
    /// Known soon after the start.
    offered: Arc<OnceLock<bool>>,
}

fn missing() -> Error {
    Error::Unsupported("a file dialog without the desktop portal (xdg-desktop-portal)".into())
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

async fn choose(parent: u64, dialog: FileDialog) -> Result<Chosen> {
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
        Self {
            runtime: options.runtime.clone(),
            offered,
        }
    }

    pub fn available(&self) -> Result<()> {
        match self.offered.get() {
            Some(false) => Err(missing()),
            _ => Ok(()),
        }
    }

    pub fn choose(&self, parent: u64, dialog: FileDialog, answer: Answer<Chosen>) {
        self.runtime.spawn(async move {
            match choose(parent, dialog).await {
                Ok(chosen) => answer(chosen),
                // Whoever waits hears that there is no answer.
                Err(e) => eprintln!("krate: {e}"),
            }
        });
    }
}
