//! Extensions of the browser that come with the app (`native.extensions`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use krate_native_platform::Error;
use krate_native_platform::engine::{Extension, Extensions};
use krate_native_platform::{Desktop, dialog::Answer};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;

use super::desk::Desk;
use super::{encode, func};
use crate::registry::Registration;
use crate::shell::log;

const PATIENCE: Duration = Duration::from_secs(30);

/// An extension by its name, that of its directory.
type Declared = (String, PathBuf);

fn unsupported() -> Error {
    Error::Unsupported(
        match std::env::consts::OS {
            "linux" => "a browser extension (WebKitGTK has no API for them)",
            "macos" => "a browser extension before macOS 15.4",
            _ => "a browser extension in this WebView2 runtime",
        }
        .into(),
    )
}

/// The extensions of the app, and what they are loaded with.
pub struct ExtensionArea {
    desk: Arc<Desk>,
    declared: Vec<Declared>,
}

impl ExtensionArea {
    /// `paths` are relative to the app.
    pub fn new(desk: &Arc<Desk>, app_dir: &Path, paths: &[String]) -> Arc<Self> {
        let declared = paths.iter().map(|p| {
            let name = p.trim_end_matches('/').rsplit('/').next();
            let dir: PathBuf = p.split('/').collect();
            (name.unwrap_or_default().to_owned(), app_dir.join(dir))
        });
        Arc::new(Self {
            desk: desk.clone(),
            declared: declared.collect(),
        })
    }

    async fn ask<T: Send + 'static>(
        &self,
        what: &str,
        f: impl FnOnce(&dyn Extensions, Answer<Result<T, Error>>) -> Result<(), Error> + Send + 'static,
    ) -> HostResult<T> {
        let ask = move |d: &dyn Desktop, answer: Answer<_>| {
            f(d.extensions().ok_or_else(unsupported)?, answer)
        };
        self.desk.ask_engine(what, PATIENCE, ask).await
    }

    async fn load(&self, dir: &Path) -> HostResult<Extension> {
        // The engines want the whole path.
        let dir = std::path::absolute(dir)
            .map_err(|e| HostError::internal(format!("{}: {e}", dir.display())))?;
        self.ask("the extension", move |e, answer| e.load(&dir, answer))
            .await
    }

    /// Loads all of them, once there is a window.
    pub async fn load_all(&self) {
        for (name, dir) in &self.declared {
            if let Err(e) = self.load(dir).await {
                log(format_args!("extension {name}: {}", e.message));
            }
        }
    }

    /// Whether this app can have any.
    pub async fn available(&self) -> bool {
        let has = self.desk.on_main(|d| Ok(d.extensions().is_some()));
        has.await.unwrap_or(false)
    }
}

pub fn area(area: &Arc<ExtensionArea>) -> Vec<Registration> {
    let (names, list, load, remove) = (area.clone(), area.clone(), area.clone(), area.clone());
    vec![
        func("krate/extension.declared", move |_, args| {
            let area = names.clone();
            async move {
                args.done()?;
                encode(&area.declared.iter().map(|(n, _)| n).collect::<Vec<_>>())
            }
        }),
        func("krate/extension.list", move |_, args| {
            let area = list.clone();
            async move {
                args.done()?;
                let all = area.ask("the list of extensions", |e, answer| e.list(answer));
                encode(&all.await?)
            }
        }),
        func("krate/extension.load", move |_, mut args| {
            let area = load.clone();
            async move {
                let name: String = args.required("name")?;
                args.done()?;
                let found = area.declared.iter().find(|(n, _)| *n == name);
                let (_, dir) = found.ok_or_else(|| {
                    HostError::not_found(format!(
                        "no extension {name:?} is declared (native.extensions)"
                    ))
                })?;
                encode(&area.load(dir).await?)
            }
        }),
        func("krate/extension.remove", move |_, mut args| {
            let area = remove.clone();
            async move {
                let id: String = args.required("id")?;
                args.done()?;
                let wanted = id.clone();
                let gone = area.ask("the extension", move |e, answer| e.remove(&wanted, answer));
                if gone.await? {
                    Ok(Payload::null())
                } else {
                    Err(HostError::not_found(format!("no extension with id {id:?}")))
                }
            }
        }),
    ]
}
