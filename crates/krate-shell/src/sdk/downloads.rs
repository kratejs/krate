//! Files the pages download, and where they go.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use krate_native_platform::dialog::{FileDialog, FileMode};
use krate_native_platform::download::{
    ChooseDownload, Download, DownloadRequest, DownloadState, free_path, safe_name,
};
use krate_native_proto::HostError;
use krate_native_proto::wire::Payload;
use serde::{Deserialize, Serialize};

use super::desk::Desk;
use super::{encode, func};
use crate::registry::Registration;

/// How many that are over the list remembers.
const FINISHED: usize = 50;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Options {
    /// Empty asks for every file.
    dir: String,
    /// Asks although there is a directory.
    ask: bool,
}

/// A download as pages see it.
#[derive(Debug, Clone, Serialize)]
struct Info {
    id: u64,
    view: String,
    url: String,
    path: String,
    state: DownloadState,
    received: u64,
    /// -1 when it is not known.
    total: i64,
    error: String,
}

/// The downloads of the app and where they go.
#[derive(Default)]
pub struct Known {
    options: Options,
    /// In the order they came.
    all: Vec<Info>,
}

impl Known {
    fn update(&mut self, info: Info) {
        match self.all.iter_mut().find(|i| i.id == info.id) {
            Some(old) => *old = info,
            None => self.all.push(info),
        }
        let over = self.all.iter().filter(|i| i.state.is_over()).count();
        let mut old = over.saturating_sub(FINISHED);
        self.all.retain(|i| {
            let goes = old > 0 && i.state.is_over();
            old -= usize::from(goes);
            !goes
        });
    }
}

/// The folder for downloads of the user, or their home.
fn default_dir() -> PathBuf {
    let Some(home) = std::env::home_dir().filter(|h| h.is_absolute()) else {
        return std::env::temp_dir();
    };
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

impl Desk {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Something happened to a download. Called on the main thread.
    pub fn downloaded(&self, d: &Download) {
        let views = self.windows.views();
        let view = views.iter().find(|v| Some(v.view) == d.view);
        let info = Info {
            id: d.id,
            view: view.map_or_else(String::new, |v| v.id.to_string()),
            url: d.url.clone(),
            path: d.path.to_string_lossy().into_owned(),
            state: d.state,
            received: d.received,
            total: d.total.and_then(|t| i64::try_from(t).ok()).unwrap_or(-1),
            error: d.error.clone(),
        };
        self.known().update(info.clone());
        self.download_events.publish(&info);
    }

    async fn place(&self, r: DownloadRequest) -> Option<PathBuf> {
        let Options { dir, ask } = self.known().options.clone();
        let name = safe_name(&r.name);
        if !dir.is_empty() && !ask {
            let free = move || {
                let dir = Path::new(&dir);
                std::fs::create_dir_all(dir).ok()?;
                Some(free_path(dir, &name))
            };
            return tokio::task::spawn_blocking(free).await.ok()?;
        }
        let dir = if dir.is_empty() {
            default_dir().to_string_lossy().into_owned()
        } else {
            dir
        };
        let views = self.windows.views();
        let from = views.iter().find(|v| Some(v.view) == r.view);
        let parent = from.map(|v| v.on);
        let dialog = FileDialog {
            mode: FileMode::Save,
            title: format!("Save {name}"),
            dir,
            name,
            confirm_overwrite: true,
            ..FileDialog::default()
        };
        let chosen = self.ask(move |d, answer| d.file_dialog(parent, dialog, answer));
        chosen.await.ok()?.into_iter().next()
    }

    /// Decides for the platform where a file goes.
    pub fn chooser(self: &Arc<Self>) -> ChooseDownload {
        let desk = self.clone();
        Arc::new(move |request| {
            let desk = desk.clone();
            Box::pin(async move { desk.place(request).await })
        })
    }
}

pub type Downloads = Mutex<Known>;

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    let (configure, list, cancel) = (desk.clone(), desk.clone(), desk.clone());
    vec![
        desk.download_events.stream("krate/downloads.events"),
        func("krate/downloads.configure", move |_, mut args| {
            let desk = configure.clone();
            async move {
                let options: Options = args.required("options")?;
                args.done()?;
                if !options.dir.is_empty() && !Path::new(&options.dir).is_absolute() {
                    return Err(HostError::bad_args(format!(
                        "krate/downloads.configure: dir {:?} must be an absolute path",
                        options.dir
                    )));
                }
                desk.app()?;
                desk.known().options = options;
                Ok(Payload::null())
            }
        }),
        func("krate/downloads.list", move |_, args| {
            let desk = list.clone();
            async move {
                args.done()?;
                let all = desk.known().all.clone();
                encode(&all)
            }
        }),
        func("krate/downloads.cancel", move |_, mut args| {
            let desk = cancel.clone();
            async move {
                let id: i64 = args.required("id")?;
                args.done()?;
                let Some(id) = u64::try_from(id).ok().filter(|id| *id > 0) else {
                    return Err(HostError::bad_args(format!(
                        "krate/downloads.cancel: {id} is not a download id"
                    )));
                };
                if desk.on_main(move |d| Ok(d.cancel_download(id))).await? {
                    Ok(Payload::null())
                } else {
                    Err(missing(id))
                }
            }
        }),
    ]
}

fn missing(id: u64) -> HostError {
    HostError::not_found(format!("no running download {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_forgets_the_oldest_that_are_over() {
        let mut known = Known::default();
        let info = |id, state| Info {
            id,
            view: "main".into(),
            url: String::new(),
            path: String::new(),
            state,
            received: 0,
            total: -1,
            error: String::new(),
        };
        known.update(info(1, DownloadState::Started));
        for id in 2..60 {
            known.update(info(id, DownloadState::Started));
            known.update(info(id, DownloadState::Completed));
        }
        assert_eq!(known.all.len(), 51);
        let ids: Vec<u64> = known.all.iter().take(3).map(|i| i.id).collect();
        assert_eq!(ids, [1, 10, 11], "one that runs stays");
        let json = serde_json::to_string(&known.all[1]).expect("json");
        assert!(
            json.contains(r#""state":"completed","received":0,"total":-1"#),
            "{json}"
        );
    }
}
