//! What the areas with a user interface share: the running app, its windows
//! and the event topics.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use krate_native_platform::chrome::ChromeEventKind;
use krate_native_platform::dialog::Answer;
use krate_native_platform::{AppHandle, Desktop, Error, Event, ViewEventKind, WindowEventKind};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use serde::Serialize;
use tokio::sync::oneshot;

use super::downloads::Downloads;
use super::fs::Scope;
use super::media::Media;
use super::port::Ports;
use super::shortcut::Handles;
use super::topic::Topic;
use crate::windows::{ViewInfo, Windows};

pub struct Desk {
    /// Set when the app starts; never in browser mode.
    app: OnceLock<AppHandle>,
    pub windows: Arc<Windows>,
    pub files: Arc<Scope>,
    pub window_events: Arc<Topic>,
    pub view_events: Arc<Topic>,
    pub drops: Arc<Topic>,
    pub menu_events: Arc<Topic>,
    pub context_events: Arc<Topic>,
    pub chrome_events: Arc<Topic>,
    pub tray_events: Arc<Topic>,
    pub download_events: Arc<Topic>,
    pub find_events: Arc<Topic>,
    pub downloads: Downloads,
    pub media: Media,
    pub ports: Arc<Ports>,
    pub power_events: Arc<Topic>,
    pub screen_events: Arc<Topic>,
    pub crash_events: Arc<Topic>,
    pub theme_events: Arc<Topic>,
    pub shortcut_events: Arc<Topic>,
    pub shortcuts: Handles,
}

#[derive(Serialize)]
struct WindowEvent<'a> {
    window: &'a str,
    kind: WindowEventKind,
}

#[derive(Serialize)]
struct ChromeEvent<'a> {
    window: &'a str,
    kind: ChromeEventKind,
    id: &'a str,
}

#[derive(Serialize)]
struct ViewEvent<'a> {
    view: &'a str,
    window: &'a str,
    kind: ViewEventKind,
    path: &'a str,
}

#[derive(Serialize)]
struct FileDrop<'a> {
    view: &'a str,
    window: &'a str,
    paths: Vec<String>,
    x: i32,
    y: i32,
}

pub fn platform_error(e: Error) -> HostError {
    match e {
        Error::Unsupported(what) => HostError::unsupported(format!("{what} is not supported here")),
        Error::Closed => HostError::not_found("the window or view is gone"),
        Error::Denied(message) => HostError::new("permission_denied", message),
        Error::Failed(message) => HostError::internal(message),
    }
}

impl Desk {
    pub fn new(windows: Arc<Windows>, files: Arc<Scope>, media: Media) -> Arc<Self> {
        Arc::new(Self {
            app: OnceLock::new(),
            files,
            window_events: Topic::new(),
            view_events: Topic::new(),
            drops: Topic::new(),
            menu_events: Topic::new(),
            context_events: Topic::new(),
            chrome_events: Topic::new(),
            tray_events: Topic::new(),
            download_events: Topic::new(),
            find_events: Topic::new(),
            downloads: Downloads::default(),
            media,
            ports: Ports::new(windows.clone()),
            windows,
            power_events: Topic::new(),
            screen_events: Topic::new(),
            crash_events: Topic::new(),
            theme_events: Topic::new(),
            shortcut_events: Topic::new(),
            shortcuts: Handles::default(),
        })
    }

    pub fn attach(&self, app: AppHandle) {
        // A process has one app.
        let _ = self.app.set(app);
    }

    pub fn app(&self) -> HostResult<&AppHandle> {
        self.app.get().ok_or_else(|| {
            HostError::unsupported("this needs a native window, which browser mode has not")
        })
    }

    /// Runs `f` on the main thread.
    pub async fn on_main<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Desktop) -> Result<T, Error> + Send + 'static,
    ) -> HostResult<T> {
        self.app()?
            .call(f)
            .await
            .map_err(|e| HostError::new("unavailable", e.to_string()))?
            .map_err(platform_error)
    }

    /// Asks for something that takes its time, and waits for the answer.
    pub async fn ask<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Desktop, Answer<T>) -> Result<(), Error> + Send + 'static,
    ) -> HostResult<T> {
        let (tx, rx) = oneshot::channel();
        // The caller may have given up when the answer comes.
        self.on_main(move |d| f(d, Box::new(move |v| drop(tx.send(v)))))
            .await?;
        rx.await
            .map_err(|_| HostError::new("unavailable", "the app is quitting"))
    }

    /// Asks the engine, which may never answer.
    pub async fn ask_engine<T: Send + 'static>(
        &self,
        what: &str,
        patience: Duration,
        f: impl FnOnce(&dyn Desktop, Answer<Result<T, Error>>) -> Result<(), Error> + Send + 'static,
    ) -> HostResult<T> {
        let answer = tokio::time::timeout(patience, self.ask(f)).await;
        let late = |_| HostError::internal(format!("{what} did not finish in time"));
        answer.map_err(late)??.map_err(platform_error)
    }

    /// The primary view of a window. The empty id means the main window.
    pub fn window(&self, id: &str) -> HostResult<ViewInfo> {
        let id = if id.is_empty() { "main" } else { id };
        self.windows
            .find(id)
            .filter(|v| v.primary)
            .ok_or_else(|| HostError::not_found(format!("no window {id:?}")))
    }

    pub fn view(&self, id: &str) -> HostResult<ViewInfo> {
        self.windows
            .find(id)
            .ok_or_else(|| HostError::not_found(format!("no view {id:?}")))
    }

    /// A view, or the first one of the main window without a name.
    pub fn view_or_main(&self, id: Option<&str>) -> HostResult<ViewInfo> {
        match id.unwrap_or_default() {
            "" => self.window(""),
            id => self.view(id),
        }
    }

    /// Publishes files dropped on a view, and lets the app read them: what
    /// the user drops on it is theirs to hand over.
    pub fn dropped(&self, on: &ViewInfo, paths: &[PathBuf], x: i32, y: i32) {
        for p in paths {
            // A file that is gone again cannot be granted.
            let _ = self.files.grant(p);
        }
        self.drops.publish(&FileDrop {
            view: &on.id,
            window: &on.window,
            paths: paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            x,
            y,
        });
    }

    /// Drops what a window or view had that is gone.
    fn gone(&self, id: &str) {
        self.media.forget(id);
        self.ports.drop_owner(id);
    }

    /// Takes the platform's events, on the main thread. Pages hear of a view
    /// or window that closed before its id becomes free again.
    pub fn event(&self, event: &Event) {
        let views = self.windows.views();
        match event {
            Event::Window { window, kind } => {
                if let Some(v) = views.iter().find(|v| v.on == *window && v.primary) {
                    self.window_events.publish(&WindowEvent {
                        window: &v.id,
                        kind: *kind,
                    });
                }
                if *kind == WindowEventKind::Closed {
                    for v in views.iter().filter(|v| v.on == *window) {
                        self.gone(&v.id);
                    }
                    self.windows.window_closed(*window);
                }
            }
            Event::View { view, kind, path } => {
                if let Some(v) = views.iter().find(|v| v.view == *view) {
                    self.view_events.publish(&ViewEvent {
                        view: &v.id,
                        window: &v.window,
                        kind: *kind,
                        path,
                    });
                }
                if matches!(kind, ViewEventKind::Removed | ViewEventKind::Closed) {
                    if let Some(v) = views.iter().find(|v| v.view == *view) {
                        self.gone(&v.id);
                    }
                    self.windows.view_closed(*view);
                }
            }
            Event::FilesDropped { view, paths, x, y } => {
                if let Some(v) = views.iter().find(|v| v.view == *view)
                    && !paths.is_empty()
                    && !v.remote
                {
                    self.dropped(v, paths, *x, *y);
                }
            }
            Event::Menu {
                id,
                window,
                checked,
            } => self.menu_clicked(id, *window, *checked),
            Event::Chrome { window, kind, id } => {
                if let Some(v) = views.iter().find(|v| v.on == *window && v.primary) {
                    self.chrome_events.publish(&ChromeEvent {
                        window: &v.id,
                        kind: *kind,
                        id,
                    });
                }
            }
            Event::Shortcut { id } => self.shortcut_pressed(id),
            Event::Download(download) => self.downloaded(download),
            Event::Find(found) => self.found(found),
            Event::Tray(event) => self.tray_clicked(event),
            Event::ContextMenu { view, click } => self.context_clicked(*view, click),
            // Those about the app and the machine are for other areas.
            Event::NavigationBlocked { .. }
            | Event::Remote { .. }
            | Event::Opened { .. }
            | Event::Reopened
            | Event::DisplaysChanged
            | Event::Power(_)
            | Event::ThemeChanged
            | Event::ViewCrashed { .. } => {}
        }
    }
}
